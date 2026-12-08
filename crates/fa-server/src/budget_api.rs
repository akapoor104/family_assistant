//! The AI budget (WP-4.3): the admin's Settings screen and the System
//! screen's `ai_spend`. Admins only; anyone else gets `404` as if the routes
//! did not exist (DECISIONS 75, 190). Changing the caps also needs a session
//! that began with Google sign-in, like other admin changes (DECISIONS 116).
//!
//! | Route | Answer |
//! |---|---|
//! | `GET /api/admin/ai/budget` | This month's spend, the caps, the pricing pack and the hosted steps |
//! | `PUT /api/admin/ai/budget` | Change caps (any of `family_usd`, `research_usd`, `research_daily_limit`, `plugins`) and answer as `GET` |
//!
//! Amounts are dollars; the ledger itself is in whole micro-dollars. The body
//! never holds prompt or answer text (rule 6): only plugin ids and amounts.

use std::collections::BTreeMap;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use fa_core::Role;
use fa_gateway::budget::{MAX_CAP_MICRO, usd};
use fa_gateway::{BudgetNotice, BudgetNotices, BudgetState, BudgetUpdate, Gateway, UpdateError};
use fa_notify::{Notification, Notifier, Severity};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ApiError, AppState, CurrentSession};

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/admin/ai/budget", get(show).put(change))
}

/// Sends the 80% and 100% notices to every admin. The text is amounts only
/// and the class is `public`, so it can go out by email and push as is.
pub struct BudgetAlerts(pub Notifier);

impl BudgetNotices for BudgetAlerts {
    fn send<'a>(&'a self, notice: &'a BudgetNotice) -> fa_gateway::BoxFuture<'a, ()> {
        Box::pin(async move {
            let severity = match notice.kind {
                fa_gateway::NoticeKind::Warning => Severity::Info,
                fa_gateway::NoticeKind::Stopped => Severity::ActionNeeded,
            };
            let n = Notification::core(
                severity,
                notice.title(),
                notice.body(),
                fa_core::DataClass::Public,
            );
            if let Err(e) = self.0.notify_admins(&n).await {
                tracing::warn!(error = %e, "could not send the AI budget notice");
            }
        })
    }
}

fn admin_only(current: &CurrentSession) -> Result<(), ApiError> {
    if current.member.role == Role::Admin {
        Ok(())
    } else {
        Err(ApiError::NotFound)
    }
}

fn dollars(micro: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let v = micro as f64;
    v / 1_000_000.0
}

fn gateway(state: &AppState) -> Result<&Gateway, ApiError> {
    crate::plugin_api::plugins(state)?
        .gateway()
        .ok_or(ApiError::Unavailable("ai_not_configured"))
}

async fn show(
    State(state): State<AppState>,
    current: CurrentSession,
) -> Result<Json<Value>, ApiError> {
    admin_only(&current)?;
    Ok(Json(body(gateway(&state)?).await?))
}

/// The edits. Absent fields stay as they are; `plugins` replaces the set.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    family_usd: Option<f64>,
    research_usd: Option<f64>,
    research_daily_limit: Option<u32>,
    plugins: Option<BTreeMap<String, f64>>,
}

fn to_micro(usd: f64) -> Result<u64, ApiError> {
    let micro = (usd * 1_000_000.0).round();
    #[allow(clippy::cast_precision_loss)]
    if !usd.is_finite() || micro < 0.0 || micro > MAX_CAP_MICRO as f64 {
        return Err(ApiError::Status(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid",
        ));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(micro as u64)
}

async fn change(
    State(state): State<AppState>,
    current: CurrentSession,
    Json(change): Json<Change>,
) -> Result<Json<Value>, ApiError> {
    admin_only(&current)?;
    crate::people::require_admin_change(&current)?;
    let gateway = gateway(&state)?;
    let update = BudgetUpdate {
        family_micro: change.family_usd.map(to_micro).transpose()?,
        research_micro: change.research_usd.map(to_micro).transpose()?,
        research_daily_limit: change.research_daily_limit,
        plugin_micro: change
            .plugins
            .map(|m| {
                m.into_iter()
                    .map(|(p, v)| to_micro(v).map(|v| (p, v)))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?,
    };
    match gateway.budget().update(&update).await {
        Ok(()) => {}
        Err(UpdateError::Invalid(_)) => {
            return Err(ApiError::Status(
                axum::http::StatusCode::BAD_REQUEST,
                "invalid",
            ));
        }
        Err(UpdateError::NotSetUp) => return Err(ApiError::Unavailable("ai_not_configured")),
        Err(UpdateError::Store(e)) => {
            tracing::error!(error = %e, "AI budget update");
            return Err(ApiError::Internal);
        }
    }
    tracing::info!(admin = %current.member.id, "AI budget changed by an admin");
    Ok(Json(body(gateway).await?))
}

/// Why hosted steps cannot be used right now, if they cannot.
fn hosted_reason(gateway: &Gateway, state: BudgetState) -> Option<&'static str> {
    let models: Vec<String> = gateway
        .ladder()
        .hosted_models()
        .into_iter()
        .map(|(_, m)| m)
        .collect();
    if models.is_empty() {
        return Some("not_configured");
    }
    if let Some(problem) = gateway
        .budget()
        .pricing_problem(models.iter().map(String::as_str))
    {
        return Some(problem);
    }
    (state == BudgetState::Stopped).then_some("monthly_cap")
}

async fn body(gateway: &Gateway) -> Result<Value, ApiError> {
    let report = gateway
        .budget()
        .report()
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "AI budget report");
            ApiError::Internal
        })?
        .ok_or(ApiError::Unavailable("ai_not_configured"))?;
    let priced = |model: &str| {
        report
            .pricing
            .models
            .iter()
            .any(|m| m.rsplit('/').next() == Some(model))
    };
    let steps: Vec<Value> = gateway
        .ladder()
        .hosted_models()
        .into_iter()
        .map(|(step, model)| {
            json!({
                "step": step.name(),
                "model": model,
                "priced": priced(&model),
            })
        })
        .collect();
    let plugin_caps: BTreeMap<_, _> = report
        .caps
        .plugin_micro
        .iter()
        .map(|(p, c)| (p.clone(), dollars(*c)))
        .collect();
    let by_plugin: Vec<Value> = report
        .by_plugin
        .iter()
        .map(|p| {
            json!({
                "plugin": p.plugin,
                "calls": p.calls,
                "usd": dollars(p.cost_micro),
                "research_usd": dollars(p.research_micro),
            })
        })
        .collect();
    let reason = hosted_reason(gateway, report.state);
    Ok(json!({
        "month": report.month,
        "state": report.state.name(),
        "percent": report.percent,
        "caps": {
            "family_usd": dollars(report.caps.family_micro),
            "research_usd": dollars(report.caps.research_micro),
            "research_daily_limit": report.caps.research_daily_limit,
            "plugins": plugin_caps,
        },
        "defaults": {
            "family_usd": dollars(report.defaults.family_micro),
            "research_usd": dollars(report.defaults.research_micro),
            "research_daily_limit": report.defaults.research_daily_limit,
        },
        "spent": {
            "total_usd": dollars(report.spent.total_micro),
            "research_usd": dollars(report.spent.research_micro),
            "by_plugin": by_plugin,
        },
        "pricing": {
            "state": if report.pricing.reviewer.is_some() { "reviewed" } else { "unreviewed" },
            "reviewer": report.pricing.reviewer,
            "reviewed_on": report.pricing.reviewed_on,
            "checked_on": report.pricing.checked_on,
            "sources": report.pricing.sources,
            "models": report.pricing.models,
        },
        "steps": steps,
        "hosted": {
            "available": reason.is_none(),
            "reason": reason,
        },
        "cache_entries": report.cache_entries,
    }))
}

/// The System screen's `ai_spend`: `not_configured` (no hosted step is set
/// up), `unavailable` (with the reason: the pricing pack has no reviewer, a
/// model has no price, or the month's cap is reached), or `ok` or `warning`.
/// Amounts only.
pub(crate) async fn ai_spend(gateway: Option<&Gateway>) -> Result<Value, ApiError> {
    let Some(gateway) = gateway else {
        return Ok(json!({ "state": "not_configured" }));
    };
    let Some(report) = gateway.budget().report().await.map_err(|e| {
        tracing::error!(error = %e, "AI budget report");
        ApiError::Internal
    })?
    else {
        return Ok(json!({ "state": "not_configured" }));
    };
    let reason = hosted_reason(gateway, report.state);
    if reason == Some("not_configured") {
        return Ok(json!({ "state": "not_configured" }));
    }
    let state = match (reason, report.state) {
        (Some(_), _) => "unavailable",
        (None, s) => s.name(),
    };
    Ok(json!({
        "state": state,
        "reason": reason,
        "month": report.month,
        "spent_usd": dollars(report.spent.total_micro),
        "cap_usd": dollars(report.caps.family_micro),
        "percent": report.percent,
        "pricing": if report.pricing.reviewer.is_some() { "reviewed" } else { "unreviewed" },
        "summary": format!(
            "{} of {}",
            usd(report.spent.total_micro),
            usd(report.caps.family_micro)
        ),
    }))
}
