//! 清單與捐助的可見性判斷（0004_social）。所有對外讀取/捐助/SSE/檢舉都經 `check_wishlist`。
use crate::{error::AppError, AppState};
use axum::http::request::Parts;
use serde_json::json;
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;

/// 無向好友關係
pub async fn are_friends<'e, E: PgExecutor<'e>>(
    ex: E,
    a: Uuid,
    b: Uuid,
) -> Result<bool, sqlx::Error> {
    if a == b {
        return Ok(false);
    }
    let (x, y) = if a < b { (a, b) } else { (b, a) };
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM friendships WHERE user_a = $1 AND user_b = $2)",
    )
    .bind(x)
    .bind(y)
    .fetch_one(ex)
    .await
}

/// 從 ws_session cookie 取得登入者（可無）；不拒絕請求
pub async fn viewer(parts: &Parts, st: &AppState) -> Result<Option<Uuid>, AppError> {
    let Some(tok) = crate::session::session_token(&parts.headers) else {
        return Ok(None);
    };
    Ok(crate::session::viewer_user(&st.pool, &tok).await?)
}

/// 鎖住清單擁有者（FOR SHARE，認捐 / 轉投在清單鎖之前取）。已刪除，或停權且為個人清單 → 404，與公開頁一致；
/// 組織清單不看建立者帳號狀態（#253）。
pub(crate) async fn lock_owner(
    conn: &mut PgConnection,
    owner: Uuid,
    wishlist: Uuid,
) -> Result<(), AppError> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT u.id FROM users u WHERE u.id = $1 AND u.deleted_at IS NULL
            AND (u.blocked_at IS NULL OR EXISTS (SELECT 1 FROM wishlists w WHERE w.id = $2 AND w.org_id IS NOT NULL))
          FOR SHARE OF u",
    )
    .bind(owner)
    .bind(wishlist)
    .fetch_optional(conn)
    .await?
    .map(|_| ())
    .ok_or(AppError::NotFound)
}

/// 已在外層排除 draft/archived/刪除/下架；這裡只看 visibility。
/// 錯誤：private → 404；friends/selected 未登入 → 403 LOGIN_REQUIRED；非好友/不在名單 → 403 FRIENDS_ONLY / NOT_ALLOWED。403 皆附 `visibility` 與 `owner`（{id, display_name, handle}）供前端顯示門檻頁。
pub struct ListAccess<'a> {
    pub wishlist_id: Uuid,
    pub owner_id: Uuid,
    pub visibility: &'a str,
}

pub async fn check_wishlist(
    pool: &sqlx::PgPool,
    w: &ListAccess<'_>,
    viewer: Option<Uuid>,
) -> Result<(), AppError> {
    if viewer == Some(w.owner_id) {
        return Ok(());
    }
    let deny = |code, detail| deny(pool, w, code, detail);
    // 封鎖（任一方向）：受限清單一律 404，與 private 相同，不洩漏封鎖。public 清單走 CDN 快取，不在此處理
    if let (Some(v), "friends" | "selected") = (viewer, w.visibility) {
        if crate::friends::blocked_between(pool, w.owner_id, v).await? {
            return Err(AppError::NotFound);
        }
    }
    match w.visibility {
        "public" => Ok(()),
        "private" => Err(AppError::NotFound),
        "friends" | "selected" if viewer.is_none() => {
            deny("LOGIN_REQUIRED", "此清單僅限特定對象，請先登入").await
        }
        "friends" if are_friends(pool, w.owner_id, viewer.unwrap()).await? => Ok(()),
        "friends" => {
            // 供前端顯示「已送出 / 接受邀請」而非重複要求送出；viewer 必為 Some（None 已在上方回 LOGIN_REQUIRED）
            let v = viewer.unwrap();
            let req: Option<bool> = sqlx::query_scalar(
                "SELECT from_user = $1 FROM friend_requests WHERE (from_user = $1 AND to_user = $2) OR (from_user = $2 AND to_user = $1) LIMIT 1",
            )
            .bind(v)
            .bind(w.owner_id)
            .fetch_optional(pool)
            .await?;
            let req = req.map(|o| if o { "outgoing" } else { "incoming" });
            deny_with(
                pool,
                w,
                "FRIENDS_ONLY",
                "此清單僅限好友查看",
                json!({ "request": req }),
            )
            .await
        }
        "selected" => {
            let ok: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM close_friends c WHERE c.owner_id = $1 AND c.friend_id = $2)")
                .bind(w.owner_id).bind(viewer.unwrap()).fetch_one(pool).await?;
            if ok {
                Ok(())
            } else {
                deny("NOT_ALLOWED", "此清單僅限指定對象查看").await
            }
        }
        _ => Err(AppError::NotFound),
    }
}

async fn deny(
    pool: &sqlx::PgPool,
    w: &ListAccess<'_>,
    code: &'static str,
    detail: &str,
) -> Result<(), AppError> {
    deny_with(pool, w, code, detail, json!({})).await
}

async fn deny_with(
    pool: &sqlx::PgPool,
    w: &ListAccess<'_>,
    code: &'static str,
    detail: &str,
    more: serde_json::Value,
) -> Result<(), AppError> {
    let owner: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT display_name, handle FROM users WHERE id = $1")
            .bind(w.owner_id)
            .fetch_optional(pool)
            .await?;
    let (name, handle) = owner.unwrap_or_default();
    Err(AppError::Extra {
        status: 403,
        code,
        detail: detail.into(),
        extra: {
            let mut e = json!({
            "visibility": w.visibility, "owner": { "id": w.owner_id, "display_name": name, "handle": handle } });
            e.as_object_mut()
                .unwrap()
                .extend(more.as_object().cloned().unwrap_or_default());
            e
        },
    })
}

/// 捐助（捐助）是否對 viewer 可見：public 任何人；friends 需為捐助者好友；private 只有本人。
pub async fn claim_visible(
    pool: &sqlx::PgPool,
    level: &str,
    claimer: Uuid,
    viewer: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    Ok(match (level, viewer) {
        (_, Some(v)) if v == claimer => true,
        ("public", _) => true,
        ("friends", Some(v)) => are_friends(pool, claimer, v).await?,
        _ => false,
    })
}
