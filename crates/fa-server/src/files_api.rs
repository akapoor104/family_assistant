//! Attachment routes (`schemas/api.openapi.yaml`, WP-1.9).
//!
//! | Route | Answer |
//! |---|---|
//! | `POST /api/files` | Stores an upload for a plugin; `201` with its file reference |
//! | `GET /api/files/{file}` | The file's bytes |
//! | `DELETE /api/files/{file}` | `204` |
//!
//! A file is visible to the members who may see its plugin's data for its
//! subject: until consent lands (DECISIONS 101), its subject only, and only
//! while its plugin is live and declares the `files` service. Anything else
//! is `404`. File names and contents never reach the log.

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Multipart, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use fa_contract::{Manifest, Service};
use fa_core::{DataClass, FileId, Subject};
use fa_store::{MAX_FILE_BYTES, Member, NewFile, StoreError, StoredFile};

use crate::plugin_api::{subject_for, usable};
use crate::{ApiError, AppState, CurrentSession};

/// Room for the form's other fields and multipart framing.
const FORM_OVERHEAD: usize = 64 * 1024;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/files",
            post(upload).layer(DefaultBodyLimit::max(MAX_FILE_BYTES + FORM_OVERHEAD)),
        )
        .route("/files/{file}", get(open).delete(remove))
}

fn invalid() -> ApiError {
    ApiError::Status(StatusCode::BAD_REQUEST, "invalid")
}

fn too_large() -> ApiError {
    ApiError::Status(StatusCode::PAYLOAD_TOO_LARGE, "too_large")
}

fn unsupported() -> ApiError {
    ApiError::Status(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_type")
}

fn multipart_error(e: axum::extract::multipart::MultipartError) -> ApiError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        too_large()
    } else {
        invalid()
    }
}

fn parse_class(text: &str) -> Option<DataClass> {
    match text {
        "public" => Some(DataClass::Public),
        "personal" => Some(DataClass::Personal),
        "sensitive" => Some(DataClass::Sensitive),
        _ => None,
    }
}

fn takes_files(manifest: &Manifest) -> bool {
    manifest.permissions.allows(Service::Files)
}

#[derive(Default)]
struct Form {
    plugin: Option<String>,
    subject: Option<String>,
    data_class: Option<String>,
    file: Option<(String, Option<String>, Vec<u8>)>,
}

async fn read_form(mut multipart: Multipart) -> Result<Form, ApiError> {
    let mut form = Form::default();
    while let Some(mut field) = multipart.next_field().await.map_err(multipart_error)? {
        let name = field.name().unwrap_or("").to_owned();
        if name == "file" {
            if form.file.is_some() {
                return Err(invalid());
            }
            let file_name = field.file_name().unwrap_or("file").to_owned();
            let declared = field.content_type().map(str::to_owned);
            let mut bytes = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(multipart_error)? {
                if bytes.len() + chunk.len() > MAX_FILE_BYTES {
                    return Err(too_large());
                }
                bytes.extend_from_slice(&chunk);
            }
            form.file = Some((file_name, declared, bytes));
            continue;
        }
        let slot = match name.as_str() {
            "plugin" => &mut form.plugin,
            "subject" => &mut form.subject,
            "data_class" => &mut form.data_class,
            _ => return Err(invalid()),
        };
        let text = field.text().await.map_err(multipart_error)?;
        if text.len() > 200 || slot.is_some() {
            return Err(invalid());
        }
        *slot = Some(text);
    }
    Ok(form)
}

async fn upload(
    State(state): State<AppState>,
    current: CurrentSession,
    multipart: Multipart,
) -> Result<Response, ApiError> {
    let form = read_form(multipart).await?;
    let plugin = form.plugin.ok_or_else(invalid)?;
    let (name, declared, bytes) = form.file.ok_or_else(invalid)?;

    let active = usable(&state, &plugin, &current.member).await?;
    let manifest = active.manifest();
    if !takes_files(manifest) {
        return Err(ApiError::NotFound);
    }
    let subject = subject_for(form.subject.as_deref(), &current.member, manifest)?;
    let data_class = match form.data_class.as_deref() {
        None | Some("") => DataClass::Personal,
        Some(text) => parse_class(text).ok_or_else(invalid)?,
    };
    if data_class > manifest.permissions.data_class_max {
        return Err(invalid());
    }

    let sniffed = fa_store::sniff(&bytes).ok_or_else(unsupported)?;
    let declared = declared.as_deref().map(|t| {
        t.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    });
    match declared.as_deref() {
        None | Some("" | "application/octet-stream") => {}
        Some(t) if t == sniffed => {}
        Some(_) => return Err(unsupported()),
    }

    let stored = state
        .store()
        .files()
        .put(
            NewFile {
                plugin: manifest.id.clone(),
                subject,
                name,
                data_class,
                uploaded_by: current.member.id.clone(),
            },
            &bytes,
            state.now(),
        )
        .await
        .map_err(|e| match e {
            StoreError::Invalid(_) => unsupported(),
            other => ApiError::from(other),
        })?;
    tracing::info!(file = %stored.id, plugin = %stored.plugin, size = stored.size, "file uploaded");
    Ok((StatusCode::CREATED, Json(stored.to_ref())).into_response())
}

/// The file if this member may see it.
async fn visible(state: &AppState, member: &Member, id: &str) -> Result<StoredFile, ApiError> {
    let id = FileId::parse(id).map_err(|_| ApiError::NotFound)?;
    let file = state
        .store()
        .files()
        .get(&id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let active = usable(state, file.plugin.as_str(), member).await?;
    if !takes_files(active.manifest()) {
        return Err(ApiError::NotFound);
    }
    let own = Subject::parse(member.id.as_str()).map_err(|_| ApiError::NotFound)?;
    if file.subject != own {
        return Err(ApiError::NotFound);
    }
    Ok(file)
}

/// `Content-Disposition` with a plain fallback name and the UTF-8 name.
fn disposition(file: &StoredFile) -> HeaderValue {
    let inline = file.media_type.starts_with("image/") || file.media_type == "application/pdf";
    let plain: String = file
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " ._-()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encoded = String::new();
    for b in file.name.bytes() {
        if b.is_ascii_alphanumeric() || b".-_~".contains(&b) {
            encoded.push(char::from(b));
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    let kind = if inline { "inline" } else { "attachment" };
    HeaderValue::from_str(&format!(
        "{kind}; filename=\"{plain}\"; filename*=UTF-8''{encoded}"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

async fn open(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let file = visible(&state, &current.member, &id).await?;
    let bytes = state
        .store()
        .files()
        .read(&file)
        .await?
        .ok_or(ApiError::NotFound)?;
    let content_type = if file.media_type == "text/plain" {
        "text/plain; charset=utf-8".to_owned()
    } else {
        file.media_type.clone()
    };
    let mut resp = Response::new(Body::from(bytes.to_vec()));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    h.insert(header::CONTENT_DISPOSITION, disposition(&file));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    Ok(resp)
}

async fn remove(
    State(state): State<AppState>,
    current: CurrentSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let file = visible(&state, &current.member, &id).await?;
    state.store().files().delete(&file.id).await?;
    tracing::info!(file = %file.id, plugin = %file.plugin, "file deleted");
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_names() {
        let mut f = StoredFile {
            id: FileId::parse("fil_A").unwrap(),
            plugin: fa_core::PluginId::parse("template").unwrap(),
            subject: Subject::parse("m_a").unwrap(),
            name: "Reçu \"mai\".pdf".into(),
            media_type: "application/pdf".into(),
            size: 1,
            data_class: DataClass::Personal,
            uploaded_by: fa_core::MemberId::parse("m_a").unwrap(),
            at: chrono::Utc::now().fixed_offset(),
            linked: false,
        };
        assert_eq!(
            disposition(&f),
            "inline; filename=\"Re_u _mai_.pdf\"; filename*=UTF-8''Re%C3%A7u%20%22mai%22.pdf"
        );
        f.media_type = "text/plain".into();
        assert!(disposition(&f).to_str().unwrap().starts_with("attachment;"));
    }
}
