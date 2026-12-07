//! Tasks (WP-2.5): the Tasks screen and the Home "Today" list.
//!
//! | Route | Does |
//! |---|---|
//! | `GET /api/tasks?filter=today\|upcoming\|done\|requests&scope=mine\|children\|created` | The viewer's tasks |
//! | `GET /api/tasks/today` | Home: due today or overdue, awaiting my approval, requests, progress |
//! | `POST /api/tasks` | Makes a plain task (no plugin); may name an assignee and approver |
//! | `GET /api/tasks/{id}` | One task |
//! | `PATCH /api/tasks/{id}` | Edits a plain task the viewer made (`title`, `due`, `recurrence`, `public_title`) |
//! | `DELETE /api/tasks/{id}` | Deletes a plain task the viewer made |
//! | `POST /api/tasks/{id}/complete` | Assignee (or guardian) finishes it; awaiting approval if it has an approver |
//! | `POST /api/tasks/{id}/approve`, `.../send-back` | The approver confirms or sends it back |
//! | `POST /api/tasks/{id}/accept`, `.../decline` | The assignee answers a request |
//!
//! A viewer sees tasks assigned to them, tasks they approve, their children's
//! tasks and the plain tasks they made; any other task is `404` (DECISIONS
//! 75). A sensitive task's real title is shown to its assignee and owner
//! only; everyone else gets its public title (DECISIONS 157).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_bus::{Bucket, Scope, TaskError, Tasks, title_for};
use fa_core::{HouseholdId, MemberId, Subject};
use fa_store::{Task, TaskState};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::people::{JsonBody, invalid};
use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/tasks", get(list).post(create))
        .route("/tasks/today", get(today))
        .route("/tasks/{id}", get(one).patch(edit).delete(remove))
        .route("/tasks/{id}/complete", post(complete))
        .route("/tasks/{id}/approve", post(approve))
        .route("/tasks/{id}/send-back", post(send_back))
        .route("/tasks/{id}/accept", post(accept))
        .route("/tasks/{id}/decline", post(decline))
}

fn api_error(e: TaskError) -> ApiError {
    match e {
        TaskError::Invalid(_) => invalid(),
        TaskError::Denied(_) => ApiError::Forbidden("forbidden"),
        TaskError::NotFound => ApiError::NotFound,
        TaskError::WrongState => ApiError::Status(StatusCode::CONFLICT, "wrong_state"),
        other => {
            tracing::error!(error = %other, "tasks error");
            ApiError::Internal
        }
    }
}

/// Names for the people on tasks, and the viewer's children, looked up once.
struct Lens {
    viewer: MemberId,
    children: Vec<MemberId>,
    /// Households the viewer is an adult of.
    adult_households: Vec<HouseholdId>,
    names: HashMap<MemberId, String>,
}

impl Lens {
    async fn new(state: &AppState, viewer: &MemberId) -> Result<Self, ApiError> {
        let store = state.store();
        let mut adult_households = Vec::new();
        for h in store.relations().households_of(viewer).await? {
            if store.relations().is_adult_of_household(viewer, &h).await? {
                adult_households.push(h);
            }
        }
        Ok(Self {
            viewer: viewer.clone(),
            children: store.relations().children_of(viewer).await?,
            adult_households,
            names: store
                .members()
                .list()
                .await?
                .into_iter()
                .map(|m| (m.id, m.name))
                .collect(),
        })
    }

    fn person(&self, id: &MemberId) -> Value {
        json!({ "id": id, "name": self.names.get(id).cloned().unwrap_or_default() })
    }

    /// The task is the viewer's own: it belongs to them, or to a household
    /// they are an adult of.
    fn owns(&self, t: &Task) -> bool {
        match &t.owner {
            Subject::Member(m) => m == &self.viewer,
            Subject::Household(h) => self.adult_households.contains(h),
        }
    }

    /// A task as the viewer sees it, with what they may do to it.
    fn view(&self, t: &Task) -> Value {
        let me = &self.viewer;
        let mine = &t.assignee == me;
        let owns = self.owns(t);
        // `source` names the plugin, so it goes only to those who see the
        // real title of a sensitive task.
        let source = (owns || !t.data_class.is_sensitive()).then_some(&t.source);
        json!({
            "id": t.id,
            "title": title_for(t, owns),
            "state": t.state.as_str(),
            "due": t.due,
            "recurrence": t.recurrence,
            "severity": t.severity,
            "data_class": t.data_class,
            "source": source,
            "assignee": self.person(&t.assignee),
            "approver": t.approver.as_ref().map(|a| self.person(a)),
            "requester": t.requester.as_ref().map(|a| self.person(a)),
            "mine": mine,
            "completed_at": t.completed_at.map(|c| c.to_rfc3339()),
            "can_complete": t.state == TaskState::Open && (mine || self.children.contains(&t.assignee)),
            "can_approve": t.state == TaskState::AwaitingApproval && t.approver.as_ref() == Some(me),
            "can_answer": t.state == TaskState::Requested && mine,
            "can_edit": t.source == fa_bus::CORE_TASK_SOURCE && t.owner.as_str() == me.as_str(),
        })
    }

    fn views(&self, tasks: &[Task]) -> Vec<Value> {
        tasks.iter().map(|t| self.view(t)).collect()
    }
}

fn tasks(state: &AppState) -> Tasks {
    state.tasks()
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    filter: Option<String>,
    scope: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    current: CurrentSession,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let bucket = match q.filter.as_deref().unwrap_or("today") {
        "today" => Bucket::Today,
        "upcoming" => Bucket::Upcoming,
        "done" => Bucket::Done,
        "requests" => Bucket::Requests,
        _ => return Err(invalid()),
    };
    let scope = match q.scope.as_deref().unwrap_or("mine") {
        "mine" => Scope::Mine,
        "children" => Scope::Children,
        "created" => Scope::Created,
        _ => return Err(invalid()),
    };
    let me = &current.member.id;
    let rows = tasks(&state)
        .list(me, scope, bucket, state.now())
        .await
        .map_err(api_error)?;
    let lens = Lens::new(&state, me).await?;
    Ok(Json(json!({ "tasks": lens.views(&rows) })))
}

async fn today(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    let me = &current.member.id;
    let list = tasks(&state)
        .today_list(me, state.now())
        .await
        .map_err(api_error)?;
    let lens = Lens::new(&state, me).await?;
    Ok(Json(json!({
        "today": lens.views(&list.today),
        "approvals": lens.views(&list.approvals),
        "requests": lens.views(&list.requests),
        "done_today": list.done_today,
        "streak_days": list.streak_days,
    })))
}

async fn create(
    State(state): State<AppState>,
    current: CurrentSession,
    JsonBody(body): JsonBody<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let me = &current.member.id;
    let t = tasks(&state)
        .create_plain(me, &body, state.now())
        .await
        .map_err(api_error)?;
    let lens = Lens::new(&state, me).await?;
    Ok((StatusCode::CREATED, Json(lens.view(&t))))
}

/// Runs `act` and answers the task as the viewer now sees it.
async fn answer(
    state: &AppState,
    current: &CurrentSession,
    result: Result<Task, TaskError>,
) -> Result<Json<Value>, ApiError> {
    let t = result.map_err(api_error)?;
    let lens = Lens::new(state, &current.member.id).await?;
    Ok(Json(lens.view(&t)))
}

async fn one(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state).get(&current.member.id, &id).await;
    answer(&state, &current, r).await
}

async fn edit(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
    JsonBody(patch): JsonBody<Value>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .update_plain(&current.member.id, &id, &patch, state.now())
        .await;
    answer(&state, &current, r).await
}

async fn remove(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    tasks(&state)
        .delete_plain(&current.member.id, &id)
        .await
        .map_err(api_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn complete(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .complete(&current.member.id, &id, state.now())
        .await;
    answer(&state, &current, r).await
}

async fn approve(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .approve(&current.member.id, &id, state.now())
        .await;
    answer(&state, &current, r).await
}

async fn send_back(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .send_back(&current.member.id, &id, state.now())
        .await;
    answer(&state, &current, r).await
}

async fn accept(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .accept(&current.member.id, &id, state.now())
        .await;
    answer(&state, &current, r).await
}

async fn decline(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let r = tasks(&state)
        .decline(&current.member.id, &id, state.now())
        .await;
    answer(&state, &current, r).await
}
