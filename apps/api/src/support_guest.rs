//! Ticket-scoped email verification for guest support conversations.
use crate::{error::AppError, guest::new_token, ratelimit, session::hash_token, AppState};
use axum::{
    extract::{Path, State},
    http::{request::Parts, HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/public/support-requests/access", post(request_link))
        .route("/public/support-requests/access/exchange", post(exchange))
        .route("/public/support-requests/{id}", get(detail))
}

pub(crate) fn contact_email(raw: &str) -> Result<String, AppError> {
    let email = crate::auth::norm_email(raw)?;
    email
        .parse::<lettre::Address>()
        .map_err(|_| AppError::invalid("/email", "FORMAT", "Email 格式不正確"))?;
    Ok(email)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessRequest {
    id: Uuid,
    email: String,
    turnstile_token: Option<String>,
}

async fn request_link(
    State(st): State<AppState>,
    parts: Parts,
    Json(b): Json<AccessRequest>,
) -> Result<StatusCode, AppError> {
    let ip = crate::config::client_ip(&parts, crate::config::get());
    ratelimit::check_pool(
        &st.pool,
        &format!("support_access_ip:{}", ratelimit::ip_key(&ip)),
        30,
        3600,
    )
    .await?;
    crate::auth::require_captcha(b.turnstile_token.as_deref(), &ip).await?;
    let email = contact_email(&b.email)?;
    let (proof, hash) = new_token();
    let mut tx = st.pool.begin().await?;
    let issued = sqlx::query(
        "UPDATE support_requests SET guest_proof_hash = $3, guest_proof_until = now() + interval '15 minutes'
          WHERE id = $1 AND user_id IS NULL AND contact_email = $2
            AND (guest_proof_until IS NULL OR guest_proof_until <= now())",
    )
    .bind(b.id)
    .bind(&email)
    .bind(&hash)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if issued == 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    let key = format!("support_mail:{}", hex::encode(hash_token(&email)));
    if !ratelimit::allow(&mut *tx, &key, 3, 3600).await? {
        return Ok(StatusCode::NO_CONTENT);
    }
    tx.commit().await?;
    let cfg = crate::config::get();
    let link = format!(
        "{}/support#support_id={}&support_proof={proof}",
        cfg.app_url.trim_end_matches('/'),
        b.id
    );
    use crate::notify::Lang::*;
    let (subject, instructions) = match crate::notify::request_lang() {
        Zh => ("Wishly 客服工單", "請在 15 分鐘內開啟連結以查看客服工單。若非本人申請，請忽略此信。"),
        Hans => ("Wishly 客服工单", "请在 15 分钟内打开链接以查看客服工单。若非本人申请，请忽略此邮件。"),
        En => ("Wishly support request", "Open this link within 15 minutes to view your support request. If you didn't request it, ignore this email."),
        Vi => ("Yêu cầu hỗ trợ Wishly", "Mở liên kết trong vòng 15 phút để xem yêu cầu hỗ trợ. Nếu bạn không yêu cầu, hãy bỏ qua email này."),
        Id => ("Permintaan bantuan Wishly", "Buka tautan ini dalam 15 menit untuk melihat permintaan bantuan. Abaikan email ini jika kamu tidak memintanya."),
    };
    tokio::spawn(async move {
        if crate::notify::send_mail(cfg, &email, subject, &format!("{instructions}\n\n{link}"))
            .await
            .is_err()
        {
            tracing::warn!("support access email delivery failed");
            // Permit an immediate retry without invalidating a later request's link.
            if sqlx::query("UPDATE support_requests SET guest_proof_hash = NULL, guest_proof_until = NULL WHERE id = $1 AND guest_proof_hash = $2")
                .bind(b.id).bind(hash).execute(&st.pool).await.is_err() {
                tracing::warn!("could not clear undelivered support access proof");
            }
        }
    });
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExchangeRequest {
    id: Uuid,
    proof: String,
}

async fn exchange(
    State(st): State<AppState>,
    parts: Parts,
    Json(b): Json<ExchangeRequest>,
) -> Result<Json<Value>, AppError> {
    let ip = crate::config::client_ip(&parts, crate::config::get());
    ratelimit::check_pool(
        &st.pool,
        &format!("support_exchange_ip:{}", ratelimit::ip_key(&ip)),
        60,
        3600,
    )
    .await?;
    let (token, hash) = new_token();
    let changed = sqlx::query(
        "UPDATE support_requests SET guest_proof_hash = NULL, guest_proof_until = NULL,
            guest_session_hash = $3, guest_session_until = now() + interval '1 hour'
          WHERE id = $1 AND user_id IS NULL AND guest_proof_hash = $2 AND guest_proof_until > now()",
    )
    .bind(b.id)
    .bind(hash_token(&b.proof))
    .bind(hash)
    .execute(&st.pool)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(json!({ "token": token })))
}

pub(crate) async fn authorize(
    pool: &PgPool,
    id: Uuid,
    headers: &HeaderMap,
) -> Result<(), AppError> {
    let token = headers
        .get("x-support-token")
        .and_then(|v| v.to_str().ok())
        .ok_or(AppError::NotFound)?;
    let valid: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM support_requests WHERE id = $1 AND user_id IS NULL
            AND guest_session_hash = $2 AND guest_session_until > now())",
    )
    .bind(id)
    .bind(hash_token(token))
    .fetch_one(pool)
    .await?;
    if valid {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

async fn detail(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, AppError> {
    authorize(&st.pool, id, &headers).await?;
    let mine = crate::support_requests::MINE;
    let row = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {mine} || jsonb_build_object('reply', CASE WHEN reply_shared THEN reply END)
           FROM support_requests WHERE id = $1 AND user_id IS NULL"
    )))
    .bind(id)
    .fetch_optional(&st.pool)
    .await?
    .ok_or(AppError::NotFound)?;
    Ok(Json(row))
}
