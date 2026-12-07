//! Private follow-up messages. The ticket lock serializes new messages, closure and assignment.
use crate::{
    admin::{audit, Staff, SUPPORT},
    error::AppError,
    session::CurrentUser,
    AppState,
};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, patch},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::future::Future;
use uuid::Uuid;

type Result<T> = std::result::Result<T, AppError>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/me/support-requests/{id}/messages",
            get(messages::<CurrentUser>).post(add::<CurrentUser>),
        )
        .route(
            "/me/support-requests/{id}/messages/{message}/attachment",
            get(download::<CurrentUser>),
        )
        .route(
            "/public/support-requests/{id}/messages",
            get(messages::<HeaderMap>).post(add::<HeaderMap>),
        )
        .route(
            "/public/support-requests/{id}/messages/{message}/attachment",
            get(download::<HeaderMap>),
        )
        .route(
            "/admin/support-requests/{id}/messages",
            get(messages::<Staff>).post(add::<Staff<SUPPORT>>),
        )
        .route(
            "/admin/support-requests/{id}/messages/{message}/attachment",
            get(download::<Staff>),
        )
        .route("/admin/support-requests/assignees", get(assignees))
        .route("/admin/support-requests/{id}/assignment", patch(assign))
}

trait Participant {
    /// Validate access to this ticket. Only staff actions carry an audit actor.
    fn access(&self, pool: &PgPool, id: Uuid) -> impl Future<Output = Result<Option<Uuid>>> + Send;
}

impl Participant for CurrentUser {
    async fn access(&self, pool: &PgPool, id: Uuid) -> Result<Option<Uuid>> {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM support_requests WHERE id=$1 AND user_id=$2")
            .bind(id)
            .bind(self.id)
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::NotFound)?;
        Ok(None)
    }
}

impl Participant for HeaderMap {
    async fn access(&self, pool: &PgPool, id: Uuid) -> Result<Option<Uuid>> {
        crate::support_guest::authorize(pool, id, self).await?;
        Ok(None)
    }
}

impl<const R: u8> Participant for Staff<R> {
    async fn access(&self, pool: &PgPool, id: Uuid) -> Result<Option<Uuid>> {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM support_requests WHERE id=$1")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::NotFound)?;
        Ok(Some(self.0))
    }
}

async fn messages<A: Participant>(
    State(st): State<AppState>,
    actor: A,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>> {
    actor.access(&st.pool, id).await?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'side', side, 'body', body,
                                   'created_at', created_at, 'attachment', attachment_name IS NOT NULL)
           FROM support_messages WHERE request_id = $1 ORDER BY created_at, id",
    )
        .bind(id).fetch_all(&st.pool).await?;
    Ok(Json(json!({"data":rows})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    body: String,
    attachment: Option<Attachment>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    name: String,
    data: String,
}

const MAX_FILE: usize = 1024 * 1024;

impl Attachment {
    fn prepare(self) -> Result<(String, Vec<u8>)> {
        let name = crate::validate::text(&self.name, "/attachment/name", false)?;
        if name.chars().count() > 160 || name.contains(['/', '\\', ':']) {
            return Err(AppError::invalid(
                "/attachment/name",
                "FORMAT",
                "附件名稱無效",
            ));
        }
        let signature: &[u8] = match name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("pdf") => b"%PDF-",
            Some("jpg" | "jpeg") => &[0xff, 0xd8, 0xff],
            Some("png") => b"\x89PNG\r\n\x1a\n",
            _ => {
                return Err(AppError::invalid(
                    "/attachment/name",
                    "FORMAT",
                    "附件僅支援 PDF、JPEG 或 PNG",
                ))
            }
        };
        let size_error = || AppError::invalid("/attachment/data", "SIZE", "附件上限為 1 MiB");
        if self.data.len() > MAX_FILE.div_ceil(3) * 4 {
            return Err(size_error());
        }
        let bytes = STANDARD
            .decode(self.data)
            .map_err(|_| AppError::invalid("/attachment/data", "FORMAT", "附件編碼無效"))?;
        if bytes.len() > MAX_FILE {
            return Err(size_error());
        }
        if !bytes.starts_with(signature) {
            return Err(AppError::invalid(
                "/attachment/data",
                "FORMAT",
                "附件內容與副檔名不符",
            ));
        }
        Ok((name, crate::sealed::seal(&bytes)))
    }
}

fn closed() -> AppError {
    AppError::problem(409, "INVALID_STATE_TRANSITION", "客服請求已結案")
}

async fn add<A: Participant>(
    State(st): State<AppState>,
    actor: A,
    Path(id): Path<Uuid>,
    Json(input): Json<Message>,
) -> Result<(StatusCode, Json<Value>)> {
    let staff = actor.access(&st.pool, id).await?;
    let body = crate::validate::optional_note(Some(&input.body), "/body", 2000)?
        .ok_or_else(|| AppError::invalid("/body", "REQUIRED", "請填寫內容"))?;
    if staff.is_none() {
        crate::ratelimit::check_pool(&st.pool, &format!("support_message:{id}"), 20, 3600).await?;
    }
    let (name, data) = input
        .attachment
        .map(Attachment::prepare)
        .transpose()?
        .unzip();
    let mut tx = crate::begin_contended(&st.pool).await?;
    let (status, owner): (String, Option<Uuid>) =
        sqlx::query_as("SELECT status,user_id FROM support_requests WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
    if status != "open" {
        return Err(closed());
    }
    let (count, files): (i64, i64) = sqlx::query_as(
        "SELECT count(*),count(attachment_name) FROM support_messages WHERE request_id=$1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if count >= 200 || (name.is_some() && files >= 10) {
        return Err(AppError::problem(
            409,
            "SUPPORT_THREAD_LIMIT",
            "工單已達訊息或附件數量上限",
        ));
    }
    let side = if staff.is_some() {
        "staff"
    } else {
        "requester"
    };
    let message: Uuid = sqlx::query_scalar(
        "INSERT INTO support_messages (request_id, side, body, attachment_name, attachment_data)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(id)
    .bind(side)
    .bind(body)
    .bind(name)
    .bind(data)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(sid) = staff {
        audit(
            &mut *tx,
            sid,
            "support_request.message",
            "support_requests",
            Some(id),
            json!({"message_id":message}),
        )
        .await?;
        if let Some(uid) = owner {
            crate::notify::enqueue(&mut *tx, uid, "support.replied", json!({})).await?;
        }
    } else {
        sqlx::query(crate::support_requests::NOTIFY_STAFF)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({"id":message}))))
}

async fn download<A: Participant>(
    State(st): State<AppState>,
    actor: A,
    Path((id, message)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>> {
    actor.access(&st.pool, id).await?;
    let (name, data): (String, Vec<u8>) = sqlx::query_as(
        "SELECT attachment_name, attachment_data FROM support_messages
          WHERE request_id = $1 AND id = $2 AND attachment_name IS NOT NULL",
    )
    .bind(id)
    .bind(message)
    .fetch_optional(&st.pool)
    .await?
    .ok_or(AppError::NotFound)?;
    let contents = crate::sealed::open(&data)
        .ok_or_else(|| AppError::problem(500, "INTERNAL_ERROR", "無法讀取附件"))?;
    Ok(Json(json!({"name":name,"data":STANDARD.encode(contents)})))
}

const ELIGIBLE: &str =
    "staff_roles && '{admin,support}'::text[] AND blocked_at IS NULL AND deleted_at IS NULL";

async fn assignees(State(st): State<AppState>, _: Staff<SUPPORT>) -> Result<Json<Value>> {
    let rows: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT jsonb_build_object('id', id, 'display_name', display_name)
         FROM users WHERE {ELIGIBLE} ORDER BY display_name, id"
    )))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(json!({"data":rows})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    assignee_id: Option<Uuid>,
}

async fn assign(
    State(st): State<AppState>,
    Staff(sid): Staff<SUPPORT>,
    Path(id): Path<Uuid>,
    Json(input): Json<Assignment>,
) -> Result<Json<Value>> {
    let mut tx = crate::begin_contended(&st.pool).await?;
    // 與 users 的取消指派 trigger 同鎖序：先鎖承辦人，再鎖工單。
    let eligible = if let Some(uid) = input.assignee_id {
        sqlx::query_scalar::<_, Uuid>(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM users WHERE id=$1 AND {ELIGIBLE} FOR SHARE"
        )))
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    } else {
        true
    };
    let (status, before): (String, Option<Uuid>) =
        sqlx::query_as("SELECT status,assignee_id FROM support_requests WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
    if status != "open" {
        return Err(closed());
    }
    if !eligible {
        return Err(AppError::invalid(
            "/assignee_id",
            "INVALID",
            "請選擇可處理客服工單的營運人員",
        ));
    }
    sqlx::query("UPDATE support_requests SET assignee_id=$2 WHERE id=$1")
        .bind(id)
        .bind(input.assignee_id)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut *tx,
        sid,
        "support_request.assign",
        "support_requests",
        Some(id),
        json!({"assignee_id":{"before":before,"after":input.assignee_id}}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"assignee_id":input.assignee_id})))
}
