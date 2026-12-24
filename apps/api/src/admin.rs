//! 營運後台：STAFF 守衛 + 清單/使用者搜尋 + system-flags + 系統公告 + 簡易統計。
//! 檢舉佇列與下架在 reports.rs（同樣使用 `Staff`）。
use crate::{error::AppError, session::CurrentUser, AppState};
use axum::{
    extract::{FromRequestParts, Path, Query, State},
    http::{header, request::Parts, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/wishlists", get(list_wishlists))
        .route("/admin/users", get(list_users))
        .route("/admin/users/{id}", patch(update_user))
        .route(
            "/admin/users/{id}/identities/{provider}",
            delete(unlink_identity),
        )
        .route("/admin/users/{id}/recovery", post(recover_user))
        .route("/admin/users/{id}/mfa", delete(reset_mfa))
        .route("/admin/audit-logs", get(list_audit_logs))
        .route("/admin/system-flags", get(list_flags))
        .route("/admin/system-flags/{key}", put(set_flag))
        .route("/admin/notices", get(list_notices).post(create_notice))
        .route("/admin/notices/{id}/disable", post(disable_notice))
        .route("/admin/notifications/requeue", post(requeue_notifications))
        .route("/admin/stats", get(stats))
        .route("/admin/analytics", get(analytics))
}

// 營運角色位元；DB 存 users.staff_roles text[]（0073），admin 涵蓋全部。
pub const ANY: u8 = 0;
pub const ADMIN: u8 = 1;
pub const FINANCE: u8 = 2;
pub const MODERATOR: u8 = 4;
pub const SUPPORT: u8 = 8;
pub const ROLES: [(&str, u8); 4] = [
    ("admin", ADMIN),
    ("finance", FINANCE),
    ("moderator", MODERATOR),
    ("support", SUPPORT),
];

pub fn role_mask(roles: &[String]) -> u8 {
    ROLES
        .iter()
        .filter(|(n, _)| roles.iter().any(|r| r == n))
        .fold(0, |m, (_, b)| m | b)
}

/// 已登入且 is_staff；已啟用 TOTP、或 system_flags.staff_mfa_required 開啟（#99，預設關）時，此 session 須在 12 小時內通過驗證。
/// 否則 401 / 403 STAFF_ONLY / MFA_REQUIRED。驗證 12 小時後失效須重驗（session.rs）。
/// `R` 為所需角色位元（任一即可，admin 一律通過）；預設 ANY＝所有營運人員共用的唯讀查詢。不足回 403 STAFF_ROLE_REQUIRED。
pub struct Staff<const R: u8 = ANY>(pub Uuid);

impl<const R: u8> FromRequestParts<AppState> for Staff<R> {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, AppError> {
        let u = CurrentUser::from_request_parts(parts, st).await?;
        require_staff(&u)?;
        require_role(&u, R)?;
        Ok(Staff(u.id))
    }
}

/// `Staff` 守衛的判斷；已持有 `CurrentUser`、只有部分分支需要 staff 時直接呼叫。
pub fn require_staff(u: &CurrentUser) -> Result<(), AppError> {
    if !u.is_staff {
        Err(AppError::problem(403, "STAFF_ONLY", "僅營運人員可使用"))
    } else if !u.mfa && (u.mfa_enabled || u.mfa_required) {
        Err(AppError::problem(403, "MFA_REQUIRED", "請先完成兩步驟驗證"))
    } else {
        Ok(())
    }
}

/// 呼叫前須已通過 `require_staff`；`need` 為 ANY 時不檢查。
pub fn require_role(u: &CurrentUser, need: u8) -> Result<(), AppError> {
    if need == ANY || u.staff_roles & (ADMIN | need) != 0 {
        Ok(())
    } else {
        Err(AppError::problem(
            403,
            "STAFF_ROLE_REQUIRED",
            "你的營運角色沒有此權限",
        ))
    }
}

/// admin.search 稽核用：搜尋字常是 Email / 電話，diff 不放個資（契約 t-audit_logs），只留可辨識的輪廓
pub(crate) fn mask_search(s: &str) -> String {
    if let Some((local, domain)) = s.split_once('@') {
        let head: String = local.chars().take(1).collect();
        return format!("{head}***@{domain}").chars().take(80).collect();
    }
    let n = s.chars().count();
    if s.chars().filter(char::is_ascii_digit).count() >= 6 {
        let tail: String = s.chars().skip(n.saturating_sub(3)).collect();
        return format!("***{tail}");
    }
    s.chars().take(80).collect()
}

pub async fn audit<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    staff: Uuid,
    action: &str,
    entity: &str,
    entity_id: Option<Uuid>,
    diff: Value,
) -> Result<(), AppError> {
    crate::audit_ctx::insert(
        ex,
        "staff",
        Some(staff),
        action,
        entity,
        entity_id,
        Some(diff),
    )
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct PageQ {
    pub cursor: Option<Uuid>,
    pub limit: Option<i64>,
    pub q: Option<String>,
    pub status: Option<String>,
    pub moderation_status: Option<String>,
    pub kind: Option<String>,
}

pub fn limit(q: &PageQ) -> i64 {
    q.limit.unwrap_or(20).clamp(1, 100)
}

/// rows 為 limit+1 筆 (id, json)；cursor 為最後一筆 id（uuid v7 時間序，opaque 給前端）。
pub fn page(mut rows: Vec<(Uuid, Value)>, limit: i64) -> Response {
    let next = if rows.len() as i64 > limit {
        rows.truncate(limit as usize);
        rows.last().map(|r| r.0)
    } else {
        None
    };
    let mut res = Json(
        json!({ "data": rows.into_iter().map(|r| r.1).collect::<Vec<_>>(), "next_cursor": next }),
    )
    .into_response();
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    res
}

async fn list_wishlists(
    State(st): State<AppState>,
    Staff(sid): Staff,
    Query(q): Query<PageQ>,
) -> Result<Response, AppError> {
    if let Some(m) = &q.moderation_status {
        if m != "ok" && m != "hidden" {
            return Err(AppError::invalid(
                "/moderation_status",
                "INVALID",
                "ok | hidden",
            ));
        }
    }
    enum_filter(
        q.status.as_deref(),
        &["draft", "active", "closed", "archived"],
        "/status",
    )?;
    let qs = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = qs {
        audit(
            &st.pool,
            sid,
            "admin.search",
            "wishlists",
            None,
            json!({ "q": mask_search(s) }),
        )
        .await?;
    }
    let mut tx = crate::staff_db::begin_read(&st.pool).await?;
    let rows: Vec<(Uuid, Value)> = sqlx::query_as(
        "SELECT w.id, jsonb_build_object('id', w.id, 'slug', w.slug::text, 'title', w.title, 'status', w.status::text, 'type', w.type::text,
           'owner', jsonb_build_object('id', u.id, 'display_name', u.display_name, 'email', u.email),
           'moderation_status', w.moderation_status::text, 'deleted_at', w.deleted_at,
           'report_count', (SELECT count(*) FROM content_reports r WHERE r.wishlist_id = w.id),
           'open_report_count', (SELECT count(*) FROM content_reports r WHERE r.wishlist_id = w.id AND r.status = 'open'),
           'created_at', w.created_at)
         FROM wishlists w JOIN users u ON u.id = w.owner_id
         WHERE true -- 已永久刪除的清單也列出（帶 deleted_at 供後台標示）
           AND ($1::text IS NULL OR w.slug = $1::bpchar OR left(u.email, length($1)) = lower($1))
           AND ($2::text IS NULL OR w.moderation_status::text = $2)
           AND ($3::uuid IS NULL OR w.id > $3)
           AND ($5::text IS NULL OR w.status::text=$5)
         ORDER BY w.id LIMIT $4")
        .bind(qs).bind(&q.moderation_status).bind(q.cursor).bind(limit(&q) + 1).bind(&q.status).fetch_all(&mut *tx).await?;
    Ok(page(rows, limit(&q)))
}

#[derive(Deserialize)]
struct UserQ {
    cursor: Option<Uuid>,
    limit: Option<i64>,
    q: Option<String>,
    status: Option<String>,
    provider: Option<String>,
}

fn enum_filter(value: Option<&str>, allowed: &[&str], pointer: &str) -> Result<(), AppError> {
    if value.is_some_and(|v| !allowed.contains(&v)) {
        return Err(AppError::invalid(pointer, "ENUM", "篩選值不正確"));
    }
    Ok(())
}

async fn list_users(
    State(st): State<AppState>,
    Staff(sid): Staff,
    Query(q): Query<UserQ>,
) -> Result<Response, AppError> {
    let lim = q.limit.unwrap_or(20).clamp(1, 100);
    enum_filter(
        q.provider.as_deref(),
        &["email", "line", "google"],
        "/provider",
    )?;
    enum_filter(
        q.status.as_deref(),
        &["active", "blocked", "deleted", "staff"],
        "/status",
    )?;
    let qs = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = qs {
        audit(
            &st.pool,
            sid,
            "admin.search",
            "users",
            None,
            json!({ "q": mask_search(s) }),
        )
        .await?;
    }
    let qid = qs.and_then(|s| s.parse::<Uuid>().ok());
    let mut tx = crate::staff_db::begin_read(&st.pool).await?;
    let rows: Vec<(Uuid, Value)> = sqlx::query_as(
        "SELECT u.id, jsonb_build_object('id', u.id, 'display_name', u.display_name, 'handle', u.handle, 'email', u.email, 'is_staff', u.is_staff, 'staff_roles', u.staff_roles, 'mfa_enabled', u.totp_enabled_at IS NOT NULL,
           'blocked', u.blocked_at IS NOT NULL, 'blocked_at', u.blocked_at, 'deleted', u.deleted_at IS NOT NULL,
           'identities', (SELECT COALESCE(jsonb_agg(jsonb_build_object('provider', i.provider::text) ORDER BY i.provider::text), '[]') FROM auth_identities i WHERE i.user_id=u.id),
           'wishlist_count', (SELECT count(*) FROM wishlists w WHERE w.owner_id = u.id AND w.deleted_at IS NULL), 'created_at', u.created_at)
         FROM users u
         WHERE ($1::text IS NULL OR u.id=$2 OR strpos(lower(u.email),lower($1))>0 OR strpos(lower(u.display_name),lower($1))>0 OR strpos(lower(u.handle),lower($1))>0)
           AND ($3::uuid IS NULL OR u.id > $3)
           AND ($5::text IS NULL OR EXISTS(SELECT 1 FROM auth_identities i WHERE i.user_id=u.id AND i.provider::text=$5))
           AND ($6::text IS NULL OR ($6='active' AND u.deleted_at IS NULL AND u.blocked_at IS NULL)
                OR ($6='blocked' AND u.deleted_at IS NULL AND u.blocked_at IS NOT NULL)
                OR ($6='deleted' AND u.deleted_at IS NOT NULL)
                OR ($6='staff' AND u.is_staff AND u.deleted_at IS NULL AND u.blocked_at IS NULL))
         ORDER BY u.id LIMIT $4")
        .bind(qs).bind(qid).bind(q.cursor).bind(lim+1).bind(&q.provider).bind(&q.status).fetch_all(&mut *tx).await?;
    Ok(page(rows, lim))
}

fn operation_reason(b: &Value) -> Result<String, AppError> {
    let reason = b.get("reason").and_then(Value::as_str).unwrap_or("");
    let reason = crate::validate::text(reason, "/reason", false)?;
    if !(1..=200).contains(&reason.chars().count()) {
        return Err(AppError::invalid(
            "/reason",
            "RANGE",
            "操作原因須為 1–200 字",
        ));
    }
    Ok(reason)
}

/// 與 staff 自行刪帳號共用鎖，避免並行降權／停權移除所有營運人員。
pub(crate) async fn lock_staff_changes(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> Result<(), AppError> {
    // ponytail: 低頻帳號管理共用交易鎖；管理吞吐量成為瓶頸時改為專用權限表的列鎖。
    sqlx::query("SELECT pg_advisory_xact_lock(871024)")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
/// 目標若是有效的 admin，且這次會失去 admin（降權 / 停權 / 刪帳），須另有一位有效 admin，否則 409 LAST_ADMIN。
/// 呼叫前須已持有 lock_staff_changes 並鎖住目標列。
pub(crate) async fn protect_last_admin(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
) -> Result<(), AppError> {
    let another: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id<>$1 AND 'admin' = ANY(staff_roles) AND deleted_at IS NULL AND blocked_at IS NULL)")
        .bind(id).fetch_one(&mut **tx).await?;
    if !another {
        return Err(AppError::problem(
            409,
            "LAST_ADMIN",
            "不能移除最後一位有效 admin",
        ));
    }
    Ok(())
}
async fn staff_transaction(
    pool: &PgPool,
    sid: Uuid,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, AppError> {
    let mut tx = pool.begin().await?;
    lock_staff_changes(&mut tx).await?;
    let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1 AND is_staff AND blocked_at IS NULL AND deleted_at IS NULL)")
        .bind(sid).fetch_one(&mut *tx).await?;
    if !valid {
        return Err(AppError::problem(403, "STAFF_ONLY", "僅營運人員可使用"));
    }
    Ok(tx)
}
async fn revoke_sessions(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
) -> Result<(), AppError> {
    sqlx::query("UPDATE sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// 把最近 7 天寄送失敗（非地址錯誤）的通知重新排入佇列。
async fn requeue_notifications(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
) -> Result<Json<Value>, AppError> {
    let mut tx = st.pool.begin().await?;
    // attempts = 1（不歸零）：下次領取是第 2 次嘗試，worker 只在第 1 次推播，已送過的推播不會再送
    let n = sqlx::query("UPDATE notifications SET status = 'pending', attempts = 1, scheduled_at = now()
                          WHERE status = 'failed' AND scheduled_at > now() - interval '7 days' AND last_error IS DISTINCT FROM 'bad address'")
        .execute(&mut *tx).await?.rows_affected();
    audit(
        &mut *tx,
        sid,
        "notification.requeue",
        "notifications",
        None,
        json!({ "requeued": n }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "requeued": n })))
}

/// 停權：admin 或 moderator（停權營運人員只限 admin）；改營運角色（staff_roles，或舊的 is_staff）只限 admin。
async fn update_user(
    State(st): State<AppState>,
    u: CurrentUser,
    Path(id): Path<Uuid>,
    Json(b): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_staff(&u)?;
    require_role(&u, MODERATOR)?;
    let sid = u.id;
    let reason = operation_reason(&b)?;
    for key in ["blocked", "is_staff"] {
        if b.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(AppError::invalid(
                &format!("/{key}"),
                "TYPE",
                "須為 boolean",
            ));
        }
    }
    let req_roles: Option<Vec<String>> = match b.get("staff_roles") {
        None => None,
        Some(v) => {
            let arr = v
                .as_array()
                .ok_or_else(|| AppError::invalid("/staff_roles", "TYPE", "須為字串陣列"))?;
            let mut out = vec![];
            for r in arr {
                let r = r
                    .as_str()
                    .filter(|r| ROLES.iter().any(|(n, _)| n == r))
                    .ok_or_else(|| {
                        AppError::invalid("/staff_roles", "INVALID", "未知的營運角色")
                    })?;
                if !out.iter().any(|x| x == r) {
                    out.push(r.to_string());
                }
            }
            out.sort();
            Some(out)
        }
    };
    let role_change = req_roles.is_some() || b.get("is_staff").is_some();
    if b.get("blocked").is_none() && !role_change {
        return Err(AppError::invalid(
            "/",
            "REQUIRED",
            "須提供停權或 staff 設定",
        ));
    }
    if role_change {
        require_role(&u, ADMIN)?;
    }
    let mut tx = staff_transaction(&st.pool, sid).await?;
    let (staff, blocked, roles): (bool, bool, Vec<String>) = sqlx::query_as("SELECT is_staff, blocked_at IS NOT NULL, staff_roles FROM users WHERE id=$1 AND deleted_at IS NULL FOR UPDATE")
        .bind(id).fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound)?;
    // 舊寫法 is_staff：true 保留既有角色、沒有就給最小的 support；false 清空
    let new_roles = match (req_roles, b.get("is_staff").and_then(Value::as_bool)) {
        (Some(r), _) => r,
        (None, Some(true)) if roles.is_empty() => vec!["support".to_string()],
        (None, Some(false)) => vec![],
        _ => roles.clone(),
    };
    let new_staff = !new_roles.is_empty();
    let new_blocked = b.get("blocked").and_then(Value::as_bool).unwrap_or(blocked);
    if staff && new_blocked != blocked {
        require_role(&u, ADMIN)?;
    }
    let was_admin = roles.iter().any(|r| r == "admin");
    if was_admin && !blocked && (new_blocked || !new_roles.iter().any(|r| r == "admin")) {
        protect_last_admin(&mut tx, id).await?;
    }
    // is_staff 由 trigger 依 staff_roles 推導（0073）
    let row: Value = sqlx::query_scalar("UPDATE users SET staff_roles=$2, blocked_at=CASE WHEN $3 THEN COALESCE(blocked_at,now()) ELSE NULL END WHERE id=$1
        RETURNING jsonb_build_object('id',id,'is_staff',is_staff,'staff_roles',staff_roles,'blocked',blocked_at IS NOT NULL,'blocked_at',blocked_at)")
        .bind(id).bind(&new_roles).bind(new_blocked).fetch_one(&mut *tx).await?;
    if new_blocked || staff != new_staff {
        revoke_sessions(&mut tx, id).await?;
    }
    // 新停權：他是有效 owner 的組織若因此沒有有效 owner，最早加入的有效 coordinator 升為 owner（不降回、不動他自己的成員資格）。
    // 鎖序 users（上面 FOR UPDATE）→ organizations（依 id）→ org_members，與 account::delete_me 一致。
    if new_blocked && !blocked {
        let orgs: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM organizations WHERE id IN (SELECT org_id FROM org_members WHERE user_id = $1 AND role = 'owner' AND disabled_at IS NULL) ORDER BY id FOR UPDATE")
            .bind(id).fetch_all(&mut *tx).await?;
        for (org, promoted) in crate::org_members::promote_coordinators(&mut *tx, &orgs).await? {
            audit(&mut *tx, sid, "org.member.update", "org_member", Some(promoted), json!({"org_id": org, "role": ["coordinator", "owner"], "reason": "owner_suspended"})).await?;
        }
    }
    // 新停權：該使用者的待處理檢舉視為已處置。鎖序 users → content_reports；
    // 與 reports::moderate 對稱（wishlists → content_reports），status = 'open' 不可省以免覆寫已駁回的檢舉
    if new_blocked && !blocked {
        let reporters: Vec<Option<Uuid>> = sqlx::query_scalar("UPDATE content_reports SET status = 'actioned', handled_by = $2, handled_at = now(), resolution_note = $3 WHERE reported_user_id = $1 AND status = 'open' RETURNING reporter_user_id")
            .bind(id).bind(sid).bind(&reason).fetch_all(&mut *tx).await?;
        crate::notify::enqueue_report_resolved(&mut *tx, &reporters, "actioned").await?;
    }
    // 新停權：該使用者公開清單的邊緣副本要清掉（內容已改回 404）
    let purge: Vec<String> = if new_blocked && !blocked {
        sqlx::query_scalar("SELECT slug::text FROM wishlists WHERE owner_id=$1 AND org_id IS NULL AND deleted_at IS NULL AND visibility='public'")
            .bind(id).fetch_all(&mut *tx).await?
    } else {
        vec![]
    };
    if new_blocked != blocked {
        crate::notify::enqueue(
            &mut *tx,
            id,
            if new_blocked {
                "account.suspended"
            } else {
                "account.restored"
            },
            json!({}),
        )
        .await?;
    }
    audit(&mut *tx, sid, "user.update", "users", Some(id), json!({"reason":reason,"before":{"is_staff":staff,"staff_roles":roles,"blocked":blocked},"after":{"is_staff":new_staff,"staff_roles":new_roles,"blocked":new_blocked}})).await?;
    tx.commit().await?;
    if !purge.is_empty() {
        crate::cdn::purge_wishlists(purge.iter().map(|s| s.trim().to_string()).collect());
    }
    Ok(Json(row))
}

async fn unlink_identity(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
    Path((id, provider)): Path<(Uuid, String)>,
    Json(b): Json<Value>,
) -> Result<Json<Value>, AppError> {
    enum_filter(Some(&provider), &["email", "line", "google"], "/provider")?;
    let reason = operation_reason(&b)?;
    let mut tx = staff_transaction(&st.pool, sid).await?;
    let contact: Option<Option<String>> =
        sqlx::query_scalar("SELECT email FROM users WHERE id=$1 AND deleted_at IS NULL FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let contact = contact.ok_or(AppError::NotFound)?;
    crate::identities::unlink_locked(&mut tx, id, &provider, contact.as_deref()).await?;
    revoke_sessions(&mut tx, id).await?;
    audit(
        &mut *tx,
        sid,
        "user.identity_unlink",
        "users",
        Some(id),
        json!({"provider":provider,"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"unlinked":true})))
}

/// 營運人員遺失驗證器時由另一位營運人員重設；撤銷其 session，下次登入重新設定。
async fn reset_mfa(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
    Path(id): Path<Uuid>,
    Json(b): Json<Value>,
) -> Result<StatusCode, AppError> {
    let reason = operation_reason(&b)?;
    if id == sid {
        // 自己重設等於繞過第二因素；遺失驗證器要找另一位營運人員
        return Err(AppError::problem(
            409,
            "MFA_RESET_SELF",
            "不能重設自己的兩步驟驗證",
        ));
    }
    let mut tx = staff_transaction(&st.pool, sid).await?;
    let email: Option<String> = sqlx::query_scalar("UPDATE users SET totp_secret=NULL, totp_enabled_at=NULL, totp_last_step=NULL WHERE id=$1 AND deleted_at IS NULL RETURNING email")
        .bind(id).fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound)?;
    sqlx::query("DELETE FROM totp_recovery_codes WHERE user_id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    revoke_sessions(&mut tx, id).await?;
    // 通知當事人，被盜用的帳號替他人關掉第二因素時當事人能立刻發現
    crate::identities::notify(&mut tx, id, "auth.mfa_reset", "totp", email.as_deref()).await?;
    audit(
        &mut *tx,
        sid,
        "user.mfa_reset",
        "users",
        Some(id),
        json!({"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn recover_user(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
    Path(id): Path<Uuid>,
    Json(b): Json<Value>,
) -> Result<(axum::http::StatusCode, Json<Value>), AppError> {
    let reason = operation_reason(&b)?;
    let mut tx = staff_transaction(&st.pool, sid).await?;
    let (email, blocked): (Option<String>, bool) = sqlx::query_as(
        "SELECT email, blocked_at IS NOT NULL FROM users WHERE id=$1 AND deleted_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    if blocked {
        return Err(AppError::problem(
            403,
            "ACCOUNT_BLOCKED",
            "帳號已停權，請先解除停權",
        ));
    }
    let email = email.ok_or_else(|| {
        AppError::problem(
            409,
            "RECOVERY_UNAVAILABLE",
            "帳號沒有已驗證 Email，須另行核驗身分",
        )
    })?;
    // 先取得 OTP 鎖，再鎖 user，與綁定驗證碼共用鎖順序；避免持交易另取 pool 連線。
    let (_, code) =
        crate::auth::issue_otp_in_tx(&mut tx, &email, "reset", None, None, None, None, false)
            .await?;
    let valid: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE id=$1 AND email=$2 AND deleted_at IS NULL AND blocked_at IS NULL FOR SHARE")
        .bind(id).bind(&email).fetch_optional(&mut *tx).await?;
    if valid.is_none() {
        return Err(AppError::problem(
            409,
            "RECOVERY_UNAVAILABLE",
            "帳號狀態已變更，請重新查詢後再試",
        ));
    }
    // 記錄請求，不記驗證碼；OTP 與稽核一同提交，提交後才寄送。
    audit(
        &mut *tx,
        sid,
        "user.recovery",
        "users",
        Some(id),
        json!({"reason":reason}),
    )
    .await?;
    tx.commit().await?;
    crate::auth::send_otp(&email, code, "reset");
    Ok((
        axum::http::StatusCode::ACCEPTED,
        Json(json!({"requested":true})),
    ))
}

#[derive(Deserialize)]
struct AuditQ {
    cursor: Option<Uuid>,
    limit: Option<i64>,
    actor_id: Option<Uuid>,
    action: Option<String>,
    entity: Option<String>,
    entity_id: Option<Uuid>,
    from: Option<chrono::NaiveDate>,
    to: Option<chrono::NaiveDate>,
    request_id: Option<Uuid>,
}
async fn list_audit_logs(
    State(st): State<AppState>,
    _s: Staff,
    Query(q): Query<AuditQ>,
) -> Result<Response, AppError> {
    if q.from.zip(q.to).is_some_and(|(from, to)| from > to) {
        return Err(AppError::invalid(
            "/to",
            "RANGE",
            "結束日期不可早於開始日期",
        ));
    }
    let lim = q.limit.unwrap_or(20).clamp(1, 100);
    let mut tx = crate::staff_db::begin_read(&st.pool).await?;
    let rows: Vec<(Uuid,Value)> = sqlx::query_as("SELECT a.id,jsonb_build_object('id',a.id,'actor_type',a.actor_type::text,'actor_id',a.actor_id,
        'actor_name',u.display_name,'action',a.action,'entity',a.entity,'entity_id',a.entity_id,'diff',a.diff,'ip',host(a.ip),'request_id',a.request_id,'user_agent',a.user_agent,'created_at',a.created_at)
        FROM audit_logs a LEFT JOIN users u ON u.id=a.actor_id AND a.actor_type::text IN ('staff','user')
        WHERE ($1::uuid IS NULL OR a.id<$1) AND ($2::uuid IS NULL OR a.actor_id=$2)
          AND ($3::text IS NULL OR a.action=$3) AND ($4::text IS NULL OR a.entity=$4) AND ($5::uuid IS NULL OR a.entity_id=$5)
          AND ($6::date IS NULL OR a.created_at >= ($6::date::timestamp AT TIME ZONE 'Asia/Taipei'))
          AND ($7::date IS NULL OR a.created_at < (($7::date+1)::timestamp AT TIME ZONE 'Asia/Taipei'))
          AND ($9::uuid IS NULL OR a.request_id=$9)
        ORDER BY a.id DESC LIMIT $8")
        .bind(q.cursor).bind(q.actor_id).bind(&q.action).bind(&q.entity).bind(q.entity_id).bind(q.from).bind(q.to).bind(lim+1).bind(q.request_id).fetch_all(&mut *tx).await?;
    Ok(page(rows, lim))
}

async fn list_flags(State(st): State<AppState>, _s: Staff<ADMIN>) -> Result<Json<Value>, AppError> {
    let rows: Vec<(String, Value, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as("SELECT key, value, updated_at FROM system_flags ORDER BY key")
            .fetch_all(&st.pool)
            .await?;
    Ok(Json(
        json!({ "data": rows.into_iter().map(|(k, v, t)| json!({ "key": k, "value": v, "updated_at": t })).collect::<Vec<_>>() }),
    ))
}

/// 白名單 key：read_only、staff_mfa_required（boolean）。READ_ONLY_MODE 的 503 攔截不在本模組。
async fn set_flag(
    State(st): State<AppState>,
    u: CurrentUser,
    Path(key): Path<String>,
    Json(b): Json<Value>,
) -> Result<Json<Value>, AppError> {
    require_staff(&u)?;
    require_role(&u, ADMIN)?;
    let sid = u.id;
    if key != "read_only" && key != "staff_mfa_required" {
        return Err(AppError::NotFound);
    }
    let v = b
        .get("value")
        .filter(|v| v.is_boolean())
        .cloned()
        .ok_or_else(|| AppError::invalid("/value", "INVALID", "value 必須為 boolean"))?;
    if key == "staff_mfa_required" && v == json!(true) {
        // 開啟前確認不會把人鎖在外面：自己此 session 已驗證，且至少 2 位營運人員已設定（有人遺失驗證器時還有人能重設）
        if !u.mfa {
            return Err(AppError::problem(403, "MFA_REQUIRED", "請先完成兩步驟驗證"));
        }
        let ready: i64 = sqlx::query_scalar("SELECT count(*) FROM users WHERE is_staff AND totp_enabled_at IS NOT NULL AND deleted_at IS NULL AND blocked_at IS NULL")
            .fetch_one(&st.pool).await?;
        if ready < 2 {
            return Err(AppError::problem(
                409,
                "STAFF_MFA_TOO_FEW",
                "至少 2 位營運人員設定兩步驟驗證後才能開啟強制",
            ));
        }
    }
    let mut tx = st.pool.begin().await?;
    let (updated_at,): (chrono::DateTime<chrono::Utc>,) = sqlx::query_as(
        "INSERT INTO system_flags (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value RETURNING updated_at")
        .bind(&key).bind(&v).fetch_one(&mut *tx).await?;
    audit(
        &mut *tx,
        sid,
        "system_flag.set",
        "system_flags",
        None,
        json!({ "key": key, "value": v }),
    )
    .await?;
    tx.commit().await?;
    crate::flags::invalidate();
    tracing::warn!(key = %key, value = %v, "system flag changed");
    Ok(Json(
        json!({ "key": key, "value": v, "updated_at": updated_at }),
    ))
}

/// 公告列轉 JSON（level 轉 text）；$1 為 NULL 列全部（新到舊最多 100），否則只取該筆
const NOTICE_SQL: &str = "SELECT to_jsonb(t) FROM (SELECT id, title, body, level::text AS level, locale, starts_at, ends_at, disabled_at, created_at FROM system_notices WHERE $1::uuid IS NULL OR id = $1 ORDER BY created_at DESC LIMIT 100) t";

async fn list_notices(
    State(st): State<AppState>,
    _s: Staff<ADMIN>,
) -> Result<Json<Value>, AppError> {
    let rows: Vec<(Value,)> = sqlx::query_as(NOTICE_SQL)
        .bind(None::<Uuid>)
        .fetch_all(&st.pool)
        .await?;
    Ok(Json(
        json!({ "data": rows.into_iter().map(|r| r.0).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
struct NoticeIn {
    title: String,
    body: Option<String>,
    level: Option<String>,
    locale: Option<String>,
    starts_at: Option<chrono::DateTime<chrono::Utc>>,
    ends_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn create_notice(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
    Json(b): Json<NoticeIn>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 80 {
        return Err(AppError::invalid("/title", "INVALID", "title 須為 1–80 字"));
    }
    let body = b.body.unwrap_or_default();
    if body.chars().count() > 500 {
        return Err(AppError::invalid("/body", "INVALID", "body 最多 500 字"));
    }
    let level = b.level.unwrap_or_else(|| "info".into());
    if !["info", "warning", "critical"].contains(&level.as_str()) {
        return Err(AppError::invalid(
            "/level",
            "INVALID",
            "level 須為 info / warning / critical",
        ));
    }
    if b.locale
        .as_deref()
        .is_some_and(|l| !["zh-Hant", "zh-Hans", "en", "vi", "id"].contains(&l))
    {
        return Err(AppError::invalid(
            "/locale",
            "INVALID",
            "locale 不在支援的語系內",
        ));
    }
    let now = chrono::Utc::now();
    let starts_at = b.starts_at.unwrap_or(now);
    if let Some(e) = b.ends_at {
        if e <= starts_at || e <= now {
            return Err(AppError::invalid(
                "/ends_at",
                "INVALID",
                "ends_at 須晚於 starts_at 且在未來",
            ));
        }
    }
    let mut tx = st.pool.begin().await?;
    let (id,): (Uuid,) = sqlx::query_as(
        "INSERT INTO system_notices (title, body, level, locale, starts_at, ends_at, created_by)
         VALUES ($1, $2, $3::notice_level, $4, $5, $6, $7) RETURNING id",
    )
    .bind(title)
    .bind(&body)
    .bind(&level)
    .bind(&b.locale)
    .bind(starts_at)
    .bind(b.ends_at)
    .bind(sid)
    .fetch_one(&mut *tx)
    .await?;
    audit(
        &mut *tx,
        sid,
        "system_notice.create",
        "system_notices",
        Some(id),
        json!({ "level": level, "locale": b.locale, "starts_at": starts_at, "ends_at": b.ends_at }),
    )
    .await?;
    let (v,): (Value,) = sqlx::query_as(NOTICE_SQL)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(v)))
}

/// 冪等：已停用的不改 disabled_at
async fn disable_notice(
    State(st): State<AppState>,
    Staff(sid): Staff<ADMIN>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, AppError> {
    let mut tx = st.pool.begin().await?;
    let found = sqlx::query(
        "UPDATE system_notices SET disabled_at = COALESCE(disabled_at, now()) WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if found.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    audit(
        &mut *tx,
        sid,
        "system_notice.disable",
        "system_notices",
        Some(id),
        json!({}),
    )
    .await?;
    let (v,): (Value,) = sqlx::query_as(NOTICE_SQL)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(v))
}

/// 最簡統計：直接聚合現有表，不引入第三方。
pub async fn stats_json(pool: &mut sqlx::PgConnection) -> Result<Value, sqlx::Error> {
    let (v,): (Value,) = sqlx::query_as(
        "SELECT jsonb_build_object(
           'users', (SELECT count(*) FROM users WHERE deleted_at IS NULL),
           'wishlists', (SELECT count(*) FROM wishlists WHERE deleted_at IS NULL),
           'active_wishlists', (SELECT count(*) FROM wishlists WHERE deleted_at IS NULL AND status = 'active'),
           'hidden_wishlists', (SELECT count(*) FROM wishlists WHERE moderation_status = 'hidden'),
           'claims_by_status', (SELECT COALESCE(jsonb_object_agg(s, n), '{}') FROM (SELECT status::text s, count(*) n FROM claims GROUP BY 1) t),
           'pending_orgs', (SELECT count(*) FROM organizations WHERE verification_status = 'pending'),
           'pending_permits', (SELECT count(*) FROM org_permits p JOIN organizations o ON o.id = p.org_id WHERE p.status = 'pending' AND o.verification_status = 'verified'),
           'pending_orders', (SELECT count(*) FROM purchase_orders WHERE status = 'pending'),
           'requested_refunds', (SELECT count(*) FROM cash_refund_requests WHERE status = 'requested'),
           'disputed_topups', (SELECT count(*) FROM topups WHERE status = 'disputed'),
           'open_debts', (SELECT count(*) FROM wallet_debts WHERE status = 'open'),
           'open_reports', (SELECT count(*) FROM content_reports WHERE status = 'open'),
           'open_support_requests', (SELECT count(*) FROM support_requests WHERE status = 'open'),
           'staff_mfa', (SELECT count(*) FROM users WHERE is_staff AND totp_enabled_at IS NOT NULL AND deleted_at IS NULL AND blocked_at IS NULL),
           'notifications_by_status', (SELECT COALESCE(jsonb_object_agg(s, n), '{}') FROM (SELECT status::text s, count(*) n FROM notifications GROUP BY 1) t),
           'audit_last_7d', (SELECT COALESCE(jsonb_object_agg(a, n), '{}') FROM (SELECT action a, count(*) n FROM audit_logs WHERE created_at > now() - interval '7 days' GROUP BY 1) t),
           'flags', (SELECT COALESCE(jsonb_object_agg(key, value), '{}') FROM system_flags))")
        .fetch_one(pool).await?;
    Ok(v)
}

async fn stats(State(st): State<AppState>, _s: Staff) -> Result<Json<Value>, AppError> {
    let pool = &st.pool;
    let v = crate::staff_db::cached("stats".into(), || async move {
        let mut tx = crate::staff_db::begin_read(pool).await?;
        Ok::<_, AppError>(stats_json(&mut tx).await?)
    })
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct AnalyticsQ {
    days: Option<i32>,
}

/// 營運分析：日界線 Asia/Taipei；distribution / birthday_month 小樣本（1..4）輸出 null（k=5）。
async fn analytics(
    State(st): State<AppState>,
    _s: Staff,
    Query(q): Query<AnalyticsQ>,
) -> Result<Response, AppError> {
    let days = q.days.unwrap_or(30);
    if !(7..=365).contains(&days) {
        return Err(AppError::invalid(
            "/days",
            "OUT_OF_RANGE",
            "days 須介於 7 到 365",
        ));
    }
    let pool = &st.pool;
    let v = crate::staff_db::cached(format!("analytics:{days}"), || async move {
    let mut tx = crate::staff_db::begin_read(pool).await?;
    let (mut v,): (Value,) = sqlx::query_as(
        "WITH b AS (SELECT (now() AT TIME ZONE 'Asia/Taipei')::date AS today),
         r AS (SELECT today - ($1 - 1) AS d0, today FROM b),
         -- 區間起點（含）的 timestamptz
         lo AS (SELECT d0::timestamp AT TIME ZONE 'Asia/Taipei' AS t FROM r),
         cu AS (SELECT * FROM users WHERE deleted_at IS NULL AND NOT is_staff AND NOT EXISTS (SELECT 1 FROM wishlists d WHERE d.owner_id = users.id AND d.slug::text LIKE 'demo%')),
         wl AS (SELECT w.* FROM wishlists w JOIN cu ON cu.id = w.owner_id WHERE w.deleted_at IS NULL),
         cohort AS (SELECT id, created_at FROM cu WHERE created_at >= (SELECT t FROM lo)),
         -- 留存 cohort：台北註冊日落在區間內
         ccu AS (SELECT id, (created_at AT TIME ZONE 'Asia/Taipei')::date AS s FROM cohort),
         pu AS (SELECT * FROM cu WHERE anonymized_at IS NULL),
         rc AS (SELECT * FROM claims WHERE created_at >= (SELECT t FROM lo)),
         -- 區間內瀏覽，只取需要的欄位；不重複訪客以 visitor_id 優先、否則 IP（IP 只在 SQL 內使用，不輸出）
         sv AS (SELECT (created_at AT TIME ZONE 'Asia/Taipei')::date AS d, COALESCE(visitor_id::text, ip::text) AS vk,
                       device, country, referrer_host FROM share_views WHERE created_at >= (SELECT t FROM lo)),
         svd AS (SELECT d, count(*) AS views, count(DISTINCT vk) AS visitors FROM sv GROUP BY d),
         -- 每日趨勢：各表只掃一次再依台北日期分組
         ev(m, d) AS (
           SELECT 'signups', (created_at AT TIME ZONE 'Asia/Taipei')::date FROM cohort
           UNION ALL SELECT 'wishlists', (created_at AT TIME ZONE 'Asia/Taipei')::date FROM wl WHERE created_at >= (SELECT t FROM lo)
           UNION ALL SELECT 'claims', (created_at AT TIME ZONE 'Asia/Taipei')::date FROM rc),
         daily AS (
           SELECT gs::date d,
             count(*) FILTER (WHERE ev.m = 'signups') signups, count(*) FILTER (WHERE ev.m = 'wishlists') wishlists,
             count(*) FILTER (WHERE ev.m = 'claims') claims, COALESCE(max(svd.views), 0) views, COALESCE(max(svd.visitors), 0) visitors,
             (SELECT count(DISTINCT a.user_id) FROM user_activity_days a JOIN cu ON cu.id = a.user_id WHERE a.day = gs::date) active_users
           FROM r CROSS JOIN generate_series(r.d0, r.today, interval '1 day') gs LEFT JOIN ev ON ev.d = gs::date LEFT JOIN svd ON svd.d = gs::date GROUP BY gs),
         dist(kind, k, n) AS (
           -- 以不重複訪客計，同一人重載不會湊滿 5；device 是封閉列舉（保留鍵、小樣本轉 null），
           -- country / referrer 是開放值：鍵本身就洩漏資訊，未滿 5 的整個省略，只留前 20
           SELECT 'view_device', device, count(DISTINCT vk) FROM sv GROUP BY 2
           UNION ALL SELECT 'view_country', k, n FROM (SELECT COALESCE(country, 'unknown') k, count(DISTINCT vk) n FROM sv GROUP BY 1 HAVING count(DISTINCT vk) >= 5 ORDER BY n DESC LIMIT 20) c
           UNION ALL SELECT 'view_referrer', k, n FROM (SELECT COALESCE(referrer_host, 'direct') k, count(DISTINCT vk) n FROM sv GROUP BY 1 HAVING count(DISTINCT vk) >= 5 ORDER BY n DESC LIMIT 20) r
           UNION ALL SELECT 'provider', ai.provider::text, count(DISTINCT ai.user_id) FROM auth_identities ai JOIN cu ON cu.id = ai.user_id GROUP BY 2
           UNION ALL SELECT 'locale', locale, count(*) FROM cu GROUP BY 2
           -- 公益清單（relief 且無事件）與救災據點分開計
           UNION ALL SELECT 'wishlist_type', CASE WHEN type = 'relief' AND event_id IS NULL THEN 'charity' ELSE type::text END, count(*) FROM wl GROUP BY 2
           UNION ALL SELECT 'wishlist_visibility', visibility::text, count(*) FROM wl GROUP BY 2
           UNION ALL SELECT 'birthday_visibility', birthday_visibility::text, count(*) FROM pu WHERE birthday IS NOT NULL GROUP BY 2),
         bm AS (
           SELECT lpad(m::text, 2, '0') k, count(pu.id) n
           FROM generate_series(1, 12) m LEFT JOIN pu ON substr(pu.birthday, 1, 2) = lpad(m::text, 2, '0') GROUP BY 1)
         SELECT jsonb_build_object(
           'range', (SELECT jsonb_build_object('from', d0, 'to', today, 'days', $1) FROM r),
           'totals', jsonb_build_object(
             'users', (SELECT count(*) FROM cu),
             -- shortcut: 全表掃描算歷來不重複訪客，資料量大時改成每日彙總表
             'visitors', (SELECT count(DISTINCT COALESCE(visitor_id::text, ip::text)) FROM share_views),
             'wishlists', (SELECT count(*) FROM wl),
             'friendships', (SELECT count(*) FROM friendships)),
           'active', (SELECT jsonb_object_agg('d' || n, (
               SELECT count(DISTINCT a.user_id) FROM user_activity_days a JOIN cu ON cu.id = a.user_id
               WHERE a.day > (SELECT today FROM b) - n)) FROM unnest(ARRAY[1, 7, 30]) n),
           'daily', (SELECT jsonb_agg(jsonb_build_object('date', d, 'signups', signups, 'wishlists', wishlists,
               'claims', claims, 'views', views, 'visitors', visitors, 'active_users', active_users) ORDER BY d) FROM daily),
           -- 留存：區間內註冊且視窗已完整結束者為 cohort；視窗內任一天活躍即 retained
           'retention', (SELECT jsonb_object_agg('d' || w.k, jsonb_build_object(
               'cohort', (SELECT count(*) FROM ccu WHERE ccu.s + w.hi < (SELECT today FROM b)),
               'retained', (SELECT count(*) FROM ccu WHERE ccu.s + w.hi < (SELECT today FROM b) AND EXISTS (
                  SELECT 1 FROM user_activity_days a WHERE a.user_id = ccu.id AND a.day BETWEEN ccu.s + w.lo AND ccu.s + w.hi))))
             FROM (VALUES (1, 1, 1), (7, 7, 13), (30, 30, 59)) w(k, lo, hi)),
           'funnel', jsonb_build_object(
             'signed_up', (SELECT count(*) FROM cohort),
             'created_list', (SELECT count(*) FROM cohort WHERE EXISTS (SELECT 1 FROM wl WHERE wl.owner_id = cohort.id)),
             'published_list', (SELECT count(*) FROM cohort WHERE EXISTS (SELECT 1 FROM wl WHERE wl.owner_id = cohort.id AND wl.status <> 'draft')),
             'received_claim', (SELECT count(*) FROM cohort WHERE EXISTS (
                SELECT 1 FROM wl JOIN wishlist_items i ON i.wishlist_id = wl.id
                WHERE wl.owner_id = cohort.id AND (EXISTS (SELECT 1 FROM claims c WHERE c.item_id = i.id)
                  OR EXISTS (SELECT 1 FROM contributions k WHERE k.item_id = i.id))))),
           'claims', jsonb_build_object(
             'by_status', (SELECT COALESCE(jsonb_object_agg(s, n), '{}') FROM (SELECT status::text s, count(*) n FROM rc GROUP BY 1) t)),
           'visits', jsonb_build_object('views', (SELECT count(*) FROM sv), 'visitors', (SELECT count(DISTINCT vk) FROM sv)),
           'pwa', jsonb_build_object(
             'prompted', (SELECT count(*) FROM pwa_events WHERE event = 'pwa_install_prompted' AND created_at >= (SELECT t FROM lo)),
             'installed', (SELECT count(*) FROM pwa_events WHERE event = 'pwa_installed' AND created_at >= (SELECT t FROM lo))),
           'trust', jsonb_build_object(
             'reports', (SELECT count(*) FROM content_reports WHERE created_at >= (SELECT t FROM lo)),
             'reports_by_reason', (SELECT COALESCE(jsonb_object_agg(s, n), '{}') FROM (SELECT reason::text s, count(*) n FROM content_reports WHERE created_at >= (SELECT t FROM lo) GROUP BY 1) t),
             'login_failures', (SELECT count(*) FROM login_failures WHERE created_at >= (SELECT t FROM lo) AND pending_until IS NULL)),
           'profile', jsonb_build_object(
             'users', (SELECT count(*) FROM pu),
             'with_bio', (SELECT count(*) FROM pu WHERE bio IS NOT NULL),
             'with_birthday', (SELECT count(*) FROM pu WHERE birthday IS NOT NULL),
             'with_avatar', (SELECT count(*) FROM pu WHERE avatar_key IS NOT NULL),
             'upcoming_birthdays_30d', (SELECT count(*) FROM pu WHERE birthday IN (
                SELECT to_char((SELECT today FROM b) + i, 'MM-DD') FROM generate_series(0, 29) i))),
           'birthday_month', (SELECT jsonb_object_agg(k, CASE WHEN n BETWEEN 1 AND 4 THEN NULL ELSE to_jsonb(n) END) FROM bm),
           'distribution', (SELECT jsonb_object_agg(kind, o) FROM (
               SELECT kind, jsonb_object_agg(k, CASE WHEN n < 5 THEN NULL ELSE to_jsonb(n) END) o FROM dist GROUP BY kind) t))",
    )
    .bind(days)
    .fetch_one(&mut *tx)
    .await?;
    // 空桶整組省略後，前端仍需要這些鍵
    for k in [
        "provider",
        "locale",
        "wishlist_type",
        "wishlist_visibility",
        "birthday_visibility",
        "view_device",
        "view_country",
        "view_referrer",
    ] {
        if v["distribution"].get(k).is_none() {
            v["distribution"][k] = json!({});
        }
    }
    Ok::<_, AppError>(v)
    })
    .await?;
    let mut res = Json(v).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
