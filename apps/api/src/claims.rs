//! 捐助：POST /items/{id}/claims、PATCH/DELETE /claims/{id}（契約 4.1 / 4.2、F4 / F5）。
//! 鎖序：wishlist_items（條件式 UPDATE / FOR UPDATE）→ claims。
use crate::{
    error::AppError,
    guest::{Actor, LegacyGuest, MaybeActor},
    idempotency, ratelimit,
    session::CurrentUser,
    AppState,
};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{patch, post},
    Router,
};
use chrono::{DateTime, Utc};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/items/{id}/claims", post(create))
        .route("/claims/{id}/thank-you", post(thank_you))
        .route("/claims/{id}", patch(update).delete(cancel))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThankYouReq {
    message: String,
}

async fn thank_you(
    State(st): State<AppState>,
    owner: CurrentUser,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<Response, AppError> {
    let req: ThankYouReq = parse(&body)?;
    let message = crate::validate::optional_note(Some(&req.message), "/message", 500)?
        .ok_or_else(|| AppError::invalid("/message", "REQUIRED", "請填寫謝卡內容"))?;
    let mut tx = st.pool.begin().await?;
    let (wid, item, donor, locked, delivered, previous): (Uuid, Uuid, Option<Uuid>, bool, bool, Option<String>) =
        sqlx::query_as(
            "SELECT w.id, i.id, c.user_id, surprise_locked(w.surprise_mode, w.event_date),
                    c.status = 'delivered', c.thank_you
               FROM claims c JOIN wishlist_items i ON i.id = c.item_id JOIN wishlists w ON w.id = i.wishlist_id
              WHERE c.id = $1 AND can_manage_wishlist(w.owner_id, w.org_id, $2)
                AND i.funding_mode = 'quantity' AND i.deleted_at IS NULL AND w.deleted_at IS NULL
                AND (c.user_id IS NOT NULL OR c.guest_id IS NOT NULL) FOR UPDATE OF c")
            .bind(id).bind(owner.id).fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound)?;
    if locked {
        return Err(AppError::problem(
            403,
            "SURPRISE_LOCKED",
            "驚喜解鎖後才能寫謝卡",
        ));
    }
    if !delivered {
        return Err(AppError::problem(
            409,
            "CLAIM_NOT_DELIVERED",
            "物品送達後才能寫謝卡",
        ));
    }
    if let Some(previous) = previous {
        if previous != message {
            return Err(AppError::problem(409, "ALREADY_THANKED", "謝卡已送出"));
        }
    } else {
        // Keep the sender's response identical for anonymous donors who blocked them.
        let muted = match donor {
            Some(uid) => crate::friends::blocked_between(&mut *tx, owner.id, uid).await?,
            None => false,
        };
        if let Some(uid) = donor.filter(|_| !muted) {
            crate::notify::enqueue(
                &mut *tx,
                uid,
                "claim.thank_you",
                json!({"claim_id":id,"item_id":item,"wishlist_id":wid}),
            )
            .await?;
        }
        sqlx::query("UPDATE claims SET thank_you = $2, thank_you_muted = $3 WHERE id = $1")
            .bind(id)
            .bind(message)
            .bind(muted)
            .execute(&mut *tx)
            .await?;
        crate::dashboard::notify(&mut *tx, wid).await?;
    }
    tx.commit().await?;
    Ok(json_resp(200, &json!({"thanked":true}), false))
}

/// claims 以別名 `c` 查詢
pub const CLAIM_COLS: &str = "c.id, c.item_id, c.qty, c.status::text AS status, c.claimer_name, c.note, c.expires_at,
    c.created_at, c.updated_at, c.purchased_at, c.delivered_at, c.cancelled_at, c.visibility::text AS visibility, c.is_anonymous, c.extended_at";

#[derive(FromRow, Serialize)]
pub struct ClaimRow {
    pub id: Uuid,
    pub item_id: Uuid,
    pub qty: i32,
    pub status: String,
    pub claimer_name: String,
    pub note: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub purchased_at: Option<DateTime<Utc>>,
    pub delivered_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
    /// 登入者捐助的公開層級（public/friends/private）；舊訪客捐助為 null
    pub visibility: Option<String>,
    pub is_anonymous: bool,
    /// Q12：捐助者延長購買期限的時間（只能延長一次）
    pub extended_at: Option<DateTime<Utc>>,
}

/// trim + 字元驗證；空（含只有零寬字元）→ None
fn clean(s: Option<&str>, ptr: &str, multi: bool) -> Result<Option<String>, AppError> {
    match s {
        Some(s) => Ok(Some(crate::validate::text(s, ptr, multi)?).filter(|s| !s.is_empty())),
        None => Ok(None),
    }
}

fn parse<T: DeserializeOwned>(b: &[u8]) -> Result<T, AppError> {
    crate::error::json_body(b, || AppError::invalid("/", "INVALID", "請求內容格式錯誤"))
}

fn no_store(status: StatusCode) -> axum::http::response::Builder {
    Response::builder()
        .status(status)
        .header(header::CACHE_CONTROL, "private, no-store")
}

fn json_resp(status: i32, body: &Value, replay: bool) -> Response {
    let mut b = no_store(StatusCode::from_u16(status as u16).unwrap())
        .header(header::CONTENT_TYPE, "application/json");
    if status == 201 {
        if let Some(id) = body["claim"]["id"].as_str() {
            b = b.header(header::LOCATION, format!("/api/v1/claims/{id}"));
        }
    }
    if replay {
        b = b.header("Idempotency-Replayed", HeaderValue::from_static("true"));
    }
    b.body(axum::body::Body::from(body.to_string())).unwrap()
}

async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    actor: Actor,
    action: &str,
    claim: Uuid,
    diff: Value,
) -> Result<(), AppError> {
    let (t, id) = match actor {
        Actor::Guest(g) => ("guest", g),
        Actor::User(u) => ("user", u),
    };
    crate::audit_ctx::insert(
        &mut **tx,
        t,
        Some(id),
        action,
        "claims",
        Some(claim),
        Some(diff),
    )
    .await?;
    Ok(())
}

fn item_json(id: Uuid, needed: i32, claimed: i32) -> Value {
    json!({ "id": id, "qty_needed": needed, "qty_claimed": claimed, "qty_remaining": needed - claimed })
}

fn full(remaining: i32, want: i32) -> AppError {
    AppError::Extra {
        status: 409,
        code: "ITEM_FULLY_CLAIMED",
        detail: format!("此品項剩餘 {remaining} 件，無法再認領 {want} 件。"),
        extra: json!({ "remaining": remaining }),
    }
}

// ---------- POST /items/{id}/claims ----------

#[derive(Deserialize)]
struct CreateReq {
    qty: i32,
    note: Option<String>,
    visibility: Option<String>,
    is_anonymous: Option<bool>,
    via_item_id: Option<Uuid>,
}

pub(crate) fn share_level(v: &Option<String>) -> Result<(), AppError> {
    match v.as_deref() {
        None | Some("public" | "friends" | "private") => Ok(()),
        _ => Err(AppError::invalid(
            "/visibility",
            "ENUM",
            "visibility 只能是 public / friends / private",
        )),
    }
}

async fn create(
    State(st): State<AppState>,
    Path(item_id): Path<Uuid>,
    me: CurrentUser,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    let key = idempotency::key(&headers)?;
    let req: CreateReq = parse(&body)?;
    if !(1..=99).contains(&req.qty) {
        return Err(AppError::invalid("/qty", "RANGE", "qty 必須介於 1 與 99"));
    }
    share_level(&req.visibility)?;
    let mut req = req;
    req.note = clean(req.note.as_deref(), "/note", true)?;
    if req.note.as_deref().is_some_and(|n| n.chars().count() > 200) {
        return Err(AppError::invalid("/note", "RANGE", "備註至多 200 字"));
    }

    // 存取判斷（看得到才能捐助）：好友/名單清單；品項不存在則交給後面的 diagnose 回 404
    let wl: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT w.id, w.owner_id, w.visibility::text FROM wishlist_items i JOIN wishlists w ON w.id = i.wishlist_id
         WHERE i.id = $1 AND i.deleted_at IS NULL AND w.deleted_at IS NULL").bind(item_id).fetch_optional(&st.pool).await?;
    if let Some((wid, owner_id, vis)) = &wl {
        let viewer = Some(me.id);
        crate::access::check_wishlist(
            &st.pool,
            &crate::access::ListAccess {
                wishlist_id: *wid,
                owner_id: *owner_id,
                visibility: vis,
            },
            viewer,
        )
        .await?;
    }

    // 歸因：開交易前驗證、不加鎖；不成立就當沒帶
    let via = match &wl {
        Some((wid, ..)) => crate::support::valid_via(&st.pool, req.via_item_id, *wid)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(error = ?e, "valid_via 失敗，當作沒帶歸因");
                None
            }),
        None => None,
    };
    let route = "POST /items/{id}/claims";
    let scope = format!("user:{}:{route}", me.id);
    let hash = idempotency::request_hash(&format!("POST /items/{item_id}/claims"), &body);

    let mut tx = crate::begin_contended(&st.pool).await?;
    if let idempotency::Begin::Replay(s, b) =
        idempotency::begin(&mut tx, &scope, key, &hash).await?
    {
        return Ok(json_resp(s, &b, true));
    }
    // 限流放在重播判斷之後：重播只回放已存的回應、不產生新捐助，不消耗額度（也讓網路重試不會被誤擋）。
    // 超限時 tx 隨 return 回滾，idempotency key 不會被占用，額度重置後可用同 key 重試。
    // 計數與捐助同一個 tx（不另佔連線，避免併發時 pool 耗盡死結；429 時計數一併回滾，只算成功放行的請求）。
    // 以使用者計數，不以 IP：派對場地 Wi-Fi、電信商 CGNAT 會讓很多真人共用同一個 IP；每人每小時 30 次、同一清單 15 次。
    let w = format!("user:{}", me.id);
    ratelimit::check(&mut *tx, &format!("claim_post:{w}"), 30, 3600).await?;
    let wl_of: Option<Uuid> =
        sqlx::query_scalar("SELECT wishlist_id FROM wishlist_items WHERE id = $1")
            .bind(item_id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(wl) = wl_of {
        ratelimit::check(&mut *tx, &format!("claim_post_wl:{wl}:{w}"), 15, 3600).await?;
    }

    // 使用者 → 清單：刪帳號先鎖 users，捐助的 FK 不能反向等待。
    let name: String = sqlx::query_scalar(
        "SELECT display_name FROM users WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
    )
    .bind(me.id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::Unauthorized)?;

    // 清單 → 品項：與封存 / 強制刪除互斥，避免 UPDATE 的舊快照接受已封存清單。
    if let Some((wid, owner, ..)) = &wl {
        // 通知也引用清單擁有者；同樣要先鎖 users，避免與擁有者刪帳號互鎖。
        crate::access::lock_owner(&mut tx, *owner, *wid).await?;
        let site: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {SITE_STATUS_SQL} FROM wishlists w WHERE w.id = $1 FOR SHARE"
        )))
        .bind(wid)
        .fetch_one(&mut *tx)
        .await?;
        site_gate(site.as_deref())?;
    }
    // 4.1 (b)：條件式 UPDATE 取得 item row lock 並驗證剩餘量。
    // 偏差：加 moderation_status='ok' 與 visibility<>'private'，下架/私人清單不可捐助。
    let upd: Option<(i32, i32, Option<i32>, Option<chrono::NaiveDate>)> = sqlx::query_as(
        "UPDATE wishlist_items i SET qty_claimed = i.qty_claimed + $2
         FROM wishlists w
         WHERE i.id = $1 AND w.id = i.wishlist_id
           AND w.status = 'active' AND (w.closes_at IS NULL OR w.closes_at > now()) AND w.deleted_at IS NULL AND w.moderation_status = 'ok' AND w.visibility <> 'private'
           AND i.deleted_at IS NULL AND i.funding_mode = 'quantity' AND i.qty_claimed + $2 <= i.qty_needed
         RETURNING i.qty_needed, i.qty_claimed, w.claim_ttl_hours, w.event_date")
        .bind(item_id).bind(req.qty).fetch_optional(&mut *tx).await?;
    let Some((needed, claimed, ttl, event)) = upd else {
        tx.rollback().await?;
        return Err(diagnose(&st, item_id, req.qty).await?);
    };

    // Q12 購買期限：清單設定（NULL = 不限）；有活動日且「活動日台北 00:00 前 3 天」較早就用它，但至少保留 48 小時。
    // LEAST 忽略 NULL：沒有活動日時只看清單設定。
    let ins = sqlx::query_as::<_, ClaimRow>(sqlx::AssertSqlSafe(format!(
        "INSERT INTO claims AS c (item_id, user_id, claimer_name, qty, note, expires_at, visibility, is_anonymous, via_item_id)
         VALUES ($1, $2, $3, $4, $5,
                 CASE WHEN $6::int IS NULL THEN NULL ELSE LEAST(now() + $6::int * interval '1 hour',
                   CASE WHEN $9::date IS NOT NULL THEN GREATEST(now() + interval '48 hours', ($9::date::timestamp AT TIME ZONE 'Asia/Taipei') - interval '3 days') END) END,
                 $7::text::share_level, $8, $10)
         RETURNING {CLAIM_COLS}")))
        .bind(item_id).bind(me.id).bind(&name).bind(req.qty).bind(&req.note).bind(ttl)
        .bind(req.visibility.as_deref()) // NULL 時由 trigger 套帳號預設
        .bind(req.is_anonymous.unwrap_or(false))
        .bind(event)
        .bind(via)
        .fetch_one(&mut *tx).await;
    let claim = match ins {
        Ok(c) => c,
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {
            drop(tx);
            let id: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM claims WHERE item_id = $1 AND user_id = $2 AND status IN ('reserved','purchased','delivered')")
                .bind(item_id).bind(me.id).fetch_optional(&st.pool).await?;
            return Err(AppError::Extra {
                status: 409,
                code: "CLAIM_ALREADY_EXISTS",
                detail: "你已經要送這個品項，請改用修改數量".into(),
                extra: json!({ "claim_id": id }),
            });
        }
        Err(e) => return Err(e.into()),
    };

    audit(
        &mut tx,
        Actor::User(me.id),
        "claim.create",
        claim.id,
        json!({ "qty": req.qty }),
    )
    .await?;
    crate::notify::enqueue_purchase_reminders(&mut *tx, &[claim.id]).await?;
    crate::notify::enqueue_claim_confirmation(&mut *tx, claim.id).await?;
    let resp = json!({ "claim": claim, "item": item_json(item_id, needed, claimed) });
    idempotency::finish(&mut tx, &scope, key, 201, &resp).await?;
    let wid = wishlist_of(&mut tx, item_id).await?;
    crate::dashboard::notify(&mut *tx, wid).await?;
    tx.commit().await?;
    Ok(json_resp(201, &resp, false))
}

/// 據點的有效狀態（`wishlists` 別名須為 w）：上線中但許可已過期（台北日期）視同暫停，
/// 不必等每小時的 `permit_expiry_tick` 把 site_status 改掉；與 tick 的到期判斷相同。
pub(crate) const SITE_STATUS_SQL: &str = "CASE WHEN w.site_status = 'active' AND EXISTS (SELECT 1 FROM org_permits pm WHERE pm.id = w.permit_id AND (now() AT TIME ZONE 'Asia/Taipei')::date > pm.valid_to) THEN 'paused' ELSE w.site_status END";

/// 4.1 (d)：失敗歸因（rollback 後獨立查詢）
/// 救災據點暫停 / 結束時不接受新認捐（非據點的 site_status 為 NULL）。
pub(crate) fn site_gate(s: Option<&str>) -> Result<(), AppError> {
    match s {
        Some("paused") => Err(AppError::problem(
            409,
            "SITE_PAUSED",
            "此據點已暫停，暫不接受認領",
        )),
        Some("closed") => Err(AppError::problem(
            409,
            "SITE_CLOSED",
            "此據點已結束，不再接受認領",
        )),
        _ => Ok(()),
    }
}

async fn diagnose(st: &AppState, item_id: Uuid, want: i32) -> Result<AppError, AppError> {
    let r: Option<(bool, String, String, String, String, i32)> = sqlx::query_as(
        "SELECT (i.deleted_at IS NOT NULL OR w.deleted_at IS NOT NULL), CASE WHEN w.status = 'active' AND w.closes_at <= now() THEN 'closed' ELSE w.status::text END, w.visibility::text, w.moderation_status::text,
                i.funding_mode::text, i.qty_needed - i.qty_claimed
         FROM wishlist_items i JOIN wishlists w ON w.id = i.wishlist_id WHERE i.id = $1")
        .bind(item_id).fetch_optional(&st.pool).await?;
    Ok(match r {
        None | Some((true, ..)) => AppError::NotFound,
        Some((_, _, _, m, ..)) if m == "hidden" => AppError::WishlistRemoved,
        Some((_, s, v, ..)) if s == "draft" || v == "private" => AppError::NotFound,
        Some((_, s, ..)) if s != "active" => {
            AppError::problem(409, "WISHLIST_CLOSED", "此清單已結束，不再接受認領")
        }
        Some((_, _, _, _, f, _)) if f != "quantity" => {
            AppError::problem(409, "FUNDING_MODE_MISMATCH", "此品項不是直接送禮")
        }
        Some((.., remaining)) => full(remaining, want),
    })
}

// ---------- PATCH / DELETE /claims/{id} ----------

#[derive(Deserialize)]
struct PatchReq {
    reason: Option<String>,
    qty: Option<i32>,
    note: Option<String>,
    status: Option<String>,
    visibility: Option<String>,
    /// Q13：捐助者確認已看過品項修改（只記時間，不算狀態 / 數量變更）
    #[serde(default)]
    ack_item_change: bool,
    /// Q12：捐助者把購買期限延長 7 天（只能一次）
    #[serde(default)]
    extend: bool,
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    MaybeActor(actor): MaybeActor,
    LegacyGuest(legacy): LegacyGuest,
    body: Bytes,
) -> Result<Response, AppError> {
    let p: PatchReq = parse(&body)?;
    if p.qty.is_none()
        && p.note.is_none()
        && p.status.is_none()
        && p.visibility.is_none()
        && !p.ack_item_change
        && !p.extend
    {
        return Err(AppError::invalid(
            "/",
            "REQUIRED",
            "至少需提供 qty、note、status、visibility、ack_item_change 或 extend",
        ));
    }
    share_level(&p.visibility)?;
    if p.qty.is_some_and(|q| !(1..=99).contains(&q)) {
        return Err(AppError::invalid("/qty", "RANGE", "qty 必須介於 1 與 99"));
    }
    let mut p = p;
    if let Some(n) = p.note.as_deref() {
        p.note = Some(crate::validate::text(n, "/note", true)?);
    }
    if p.note.as_deref().is_some_and(|n| n.chars().count() > 200) {
        return Err(AppError::invalid("/note", "RANGE", "備註至多 200 字"));
    }
    if p.status
        .as_deref()
        .is_some_and(|s| !["purchased", "delivered", "cancelled"].contains(&s))
    {
        return Err(AppError::invalid(
            "/status",
            "ENUM",
            "status 只能是 purchased / delivered / cancelled",
        ));
    }
    let (claim, item) = apply(&st, id, actor, legacy, p).await?;
    Ok(json_resp(
        200,
        &json!({ "claim": claim, "item": item }),
        false,
    ))
}

/// 已 cancelled 的重複 DELETE 回 204（冪等）
async fn cancel(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    MaybeActor(actor): MaybeActor,
    LegacyGuest(legacy): LegacyGuest,
) -> Result<Response, AppError> {
    apply(
        &st,
        id,
        actor,
        legacy,
        PatchReq {
            reason: None,
            qty: None,
            note: None,
            status: Some("cancelled".into()),
            visibility: None,
            ack_item_change: false,
            extend: false,
        },
    )
    .await?;
    Ok(no_store(StatusCode::NO_CONTENT)
        .body(axum::body::Body::empty())
        .unwrap()
        .into_response())
}

async fn apply(
    st: &AppState,
    id: Uuid,
    actor: Option<Actor>,
    legacy: Option<Uuid>,
    p: PatchReq,
) -> Result<(ClaimRow, Value), AppError> {
    let actor = actor.ok_or(AppError::Unauthorized)?;
    // 加量時的存取判斷比照 create 在交易外先做：check_wishlist 另取連線，放在交易內併發時會耗盡 pool
    let access = match (&actor, p.qty) {
        (Actor::User(u), Some(_)) => {
            let w: Option<(Uuid, Uuid, String)> = sqlx::query_as(
                "SELECT w.id, w.owner_id, w.visibility::text FROM claims c
                   JOIN wishlist_items i ON i.id = c.item_id JOIN wishlists w ON w.id = i.wishlist_id
                  WHERE c.id = $1",
            )
            .bind(id)
            .fetch_optional(&st.pool)
            .await?;
            match w {
                Some((wishlist_id, owner_id, vis)) => {
                    crate::access::check_wishlist(
                        &st.pool,
                        &crate::access::ListAccess {
                            wishlist_id,
                            owner_id,
                            visibility: &vis,
                        },
                        Some(*u),
                    )
                    .await
                }
                None => Ok(()),
            }
        }
        _ => Ok(()),
    };
    let mut tx = crate::begin_contended(&st.pool).await?;
    // F5 交易邊界：先（不加鎖）取 item_id → 鎖 item → 鎖 claim
    let item_id: Uuid = sqlx::query_scalar("SELECT item_id FROM claims WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
    // 加量等同新認捐：停權擁有者的個人清單不收（公開頁 404）。users 列鎖須在品項鎖之前，與刪帳號一致
    let owner_suspended = p.qty.is_some()
        && sqlx::query_scalar::<_, bool>(
            "SELECT u.blocked_at IS NOT NULL AND w.org_id IS NULL FROM wishlist_items i
               JOIN wishlists w ON w.id = i.wishlist_id JOIN users u ON u.id = w.owner_id
              WHERE i.id = $1 FOR SHARE OF u",
        )
        .bind(item_id)
        .fetch_one(&mut *tx)
        .await?;
    let (needed, claimed, wl_status, can_manage, locked, vis, hidden, gone, past_due, site): (
        i32,
        i32,
        String,
        bool,
        bool,
        String,
        bool,
        bool,
        bool,
        Option<String>,
    ) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT i.qty_needed, i.qty_claimed, w.status::text, COALESCE(can_manage_wishlist(w.owner_id, w.org_id, $2), false),
                surprise_locked(w.surprise_mode, w.event_date),
                w.visibility::text, w.moderation_status::text = 'hidden',
                (i.deleted_at IS NOT NULL OR w.deleted_at IS NOT NULL), (w.closes_at IS NOT NULL AND w.closes_at <= now()), {SITE_STATUS_SQL}
         FROM wishlist_items i JOIN wishlists w ON w.id = i.wishlist_id
         WHERE i.id = $1 FOR UPDATE OF i"))).bind(item_id).bind(match actor { Actor::User(u) => Some(u), Actor::Guest(_) => None }).fetch_one(&mut *tx).await?;
    let (guest_id, user_id, cur, old_qty): (Option<Uuid>, Option<Uuid>, String, i32) =
        sqlx::query_as(
            "SELECT guest_id, user_id, status::text, qty FROM claims WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    // 已登入會員若同時帶著舊訪客 token，也能管理自己登入前留下的訪客捐助
    let mine = match actor {
        Actor::Guest(g) => guest_id == Some(g),
        Actor::User(u) => user_id == Some(u) || (guest_id.is_some() && guest_id == legacy),
    };
    // 清單擁有者（F5）：只能推進 delivered 或取消；驚喜鎖定期間看不到捐助，一律禁止
    let by_owner = !mine && can_manage; // 個人清單 = owner；組織據點 = 未停用的 owner / coordinator

    // 非本人一律 404，不洩漏捐助存在（F5）
    if !mine && !by_owner {
        return Err(AppError::NotFound);
    }
    if by_owner
        && (locked
            || p.qty.is_some()
            || p.note.is_some()
            || p.visibility.is_some()
            || p.ack_item_change
            || p.extend
            || !matches!(p.status.as_deref(), Some("delivered" | "cancelled")))
    {
        return Err(AppError::problem(
            403,
            "FORBIDDEN",
            "清單擁有者只能在驚喜解鎖後標記已送達或取消認領",
        ));
    }

    if p.reason.is_some() && (!can_manage || p.status.as_deref() != Some("cancelled")) {
        return Err(AppError::invalid(
            "/reason",
            "NOT_APPLICABLE",
            "僅清單管理者取消認領時可填原因",
        ));
    }
    let reason = crate::validate::optional_note(p.reason.as_deref(), "/reason", 200)?;
    if p.visibility.is_some() && user_id.is_none() {
        return Err(AppError::invalid(
            "/visibility",
            "NOT_APPLICABLE",
            "舊訪客的認領沒有公開層級設定",
        ));
    }
    let bad = || AppError::problem(409, "INVALID_STATE_TRANSITION", "不允許的狀態轉換");
    let mut new_status = cur.clone();
    if let Some(s) = p.status.as_deref() {
        match (cur.as_str(), s) {
            // 目標狀態與現況相同：冪等 no-op，回目前資料（F5）
            (a, b) if a == b => {}
            ("reserved", "purchased")
            | ("reserved" | "purchased", "delivered")
            | ("reserved" | "purchased", "cancelled") => new_status = s.into(),
            _ => return Err(bad()),
        }
    }
    // 清單結束後（CTO 決議放寬 Q2）：捐助者仍可標記已購買 / 已送達、取消、改備註與公開層級；
    // 不可改數量（下方 WISHLIST_CLOSED）與延長期限。結束當下的寬限見 grace_on_close。
    let closed =
        matches!(wl_status.as_str(), "closed" | "archived") || (wl_status == "active" && past_due);
    // Q12：延長購買期限 7 天，一次為限；清單結束後不可延長。claim 已在上面 FOR UPDATE 鎖住。
    if p.extend {
        if new_status != "reserved" {
            return Err(bad());
        }
        if closed {
            return Err(AppError::problem(
                409,
                "WISHLIST_CLOSED",
                "此清單已結束，只能取消認領",
            ));
        }
        let (has_expiry, used): (bool, bool) = sqlx::query_as(
            "SELECT expires_at IS NOT NULL, extended_at IS NOT NULL FROM claims WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if used {
            return Err(AppError::problem(
                409,
                "EXTENSION_USED",
                "購買期限只能延長一次",
            ));
        }
        if !has_expiry {
            return Err(bad());
        }
        sqlx::query("UPDATE claims SET expires_at = expires_at + interval '7 days', extended_at = now() WHERE id = $1")
            .bind(id).execute(&mut *tx).await?;
        // 舊提醒的 expires_at 已不符，寄信時 worker 會取消
        crate::notify::enqueue_purchase_reminders(&mut *tx, &[id]).await?;
    }
    let cancelling = new_status == "cancelled";
    let mut new_qty = None;
    if let (Some(q), false) = (p.qty, cancelling) {
        if !["reserved", "purchased"].contains(&cur.as_str()) {
            return Err(bad());
        }
        if wl_status != "active" || past_due {
            return Err(AppError::problem(
                409,
                "WISHLIST_CLOSED",
                "此清單已結束，無法修改數量",
            ));
        }
        let delta = q - old_qty;
        if delta > 0 && guest_id.is_some() {
            // 舊訪客捐助只保留管理權（減量 / 備註 / 取消）；加量等同新認捐，需以會員身分另行認捐
            return Err(match actor {
                Actor::Guest(_) => AppError::Unauthorized,
                Actor::User(_) => AppError::problem(
                    403,
                    "LEGACY_CLAIM_READONLY",
                    "舊訪客的送禮無法增加數量，請登入會員後再送",
                ),
            });
        }
        if delta > 0 {
            // 加量等同新認捐：套用 create 的同一組閘門（刪除 / 審核下架 / 私人 / 截止 / 看得到才能捐）
            if gone || wl_status == "draft" || vis == "private" || owner_suspended {
                return Err(AppError::NotFound);
            }
            if hidden {
                return Err(AppError::WishlistRemoved);
            }
            if past_due {
                return Err(AppError::problem(
                    409,
                    "WISHLIST_CLOSED",
                    "此清單已結束，不再接受認領",
                ));
            }
            site_gate(site.as_deref())?;
            access?;
        }
        if delta != 0 {
            let r: Option<(i32,)> = sqlx::query_as("UPDATE wishlist_items SET qty_claimed = qty_claimed + $2 WHERE id = $1 AND qty_claimed + $2 <= qty_needed RETURNING qty_claimed")
                .bind(item_id).bind(delta).fetch_optional(&mut *tx).await?;
            if r.is_none() {
                return Err(full(needed - claimed, delta));
            }
            new_qty = Some(q);
        }
    }
    if cancelling && cur != "cancelled" {
        let r = sqlx::query("UPDATE wishlist_items SET qty_claimed = qty_claimed - $2 WHERE id = $1 AND qty_claimed >= $2")
            .bind(item_id).bind(old_qty).execute(&mut *tx).await?;
        if r.rows_affected() == 0 {
            tracing::error!(%id, "qty_claimed drift");
            return Err(AppError::Db(sqlx::Error::RowNotFound));
        }
    }
    if p.ack_item_change {
        sqlx::query("UPDATE claims SET item_change_seen_at = now() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let mut claim: ClaimRow = if new_status == cur
        && new_qty.is_none()
        && p.note.is_none()
        && p.visibility.is_none()
    {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {CLAIM_COLS} FROM claims c WHERE c.id = $1"
        )))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?
    } else {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE claims c SET qty = COALESCE($2, qty), note = COALESCE($3, note), visibility = COALESCE($5::text::share_level, visibility), status = $4::text::claim_status,
               purchased_at = CASE WHEN $4::text = 'purchased' AND c.status::text <> 'purchased' THEN now() ELSE purchased_at END,
               delivered_at = CASE WHEN $4::text = 'delivered' AND c.status::text <> 'delivered' THEN now() ELSE delivered_at END,
               cancelled_at = CASE WHEN $4::text = 'cancelled' AND c.status::text <> 'cancelled' THEN now() ELSE cancelled_at END,
               expires_at = CASE WHEN $4::text <> 'reserved' THEN NULL ELSE expires_at END
             WHERE c.id = $1 RETURNING {CLAIM_COLS}")))
            .bind(id).bind(new_qty).bind(&p.note).bind(&new_status).bind(&p.visibility).fetch_one(&mut *tx).await?
    };
    // 擁有者看不到匿名者真名（與 dashboard 一致）；is_anonymous 讓前端自行在地化
    if by_owner && claim.is_anonymous {
        claim.claimer_name = "匿名朋友".into();
    }
    let (n, c): (i32, i32) =
        sqlx::query_as("SELECT qty_needed, qty_claimed FROM wishlist_items WHERE id = $1")
            .bind(item_id)
            .fetch_one(&mut *tx)
            .await?;
    if new_status != cur || new_qty.is_some() {
        let action = if by_owner {
            "claim.owner_update"
        } else {
            "claim.update"
        };
        let mut diff = json!({ "status": [cur, new_status], "qty": [old_qty, claim.qty] });
        // 原因是自由填寫的文字（可能含個資），稽核只增不改，所以只記有沒有填；原文只隨通知送出
        if reason.is_some() {
            diff["reason"] = json!(true);
        }
        audit(&mut tx, actor, action, id, diff).await?;
    }
    let wid = wishlist_of(&mut tx, item_id).await?;
    if cur != "cancelled" && new_status == "cancelled" {
        let mut payload = json!({"wishlist_id": wid, "item_id": item_id});
        if by_owner {
            if let Some(reason) = reason {
                payload["reason"] = json!(reason);
            }
            if let Some(uid) = user_id {
                crate::notify::enqueue(&mut *tx, uid, "claim.cancelled_by_owner", payload).await?;
            } else if let Some(gid) = guest_id {
                // 舊訪客：比照品項刪除的寫法，只通知有 email 的訪客
                sqlx::query(
                    "INSERT INTO notifications (guest_id, channel, kind, payload)
                             SELECT id, 'email', 'claim.cancelled_by_owner', $2 FROM guests
                              WHERE id = $1 AND email IS NOT NULL AND deleted_at IS NULL",
                )
                .bind(gid)
                .bind(payload)
                .execute(&mut *tx)
                .await?;
            }
        } else if cur == "purchased" {
            // 驚喜鎖定期間由 worker 把關；從 reserved 取消不通知
            crate::notify::enqueue_owner(&mut *tx, wid, "claim.cancelled_by_donor", payload)
                .await?;
        }
    }
    crate::dashboard::notify(&mut *tx, wid).await?;
    tx.commit().await?;
    Ok((claim, item_json(item_id, n, c)))
}

async fn wishlist_of(tx: &mut Transaction<'_, Postgres>, item_id: Uuid) -> Result<Uuid, AppError> {
    Ok(
        sqlx::query_scalar("SELECT wishlist_id FROM wishlist_items WHERE id = $1")
            .bind(item_id)
            .fetch_one(&mut **tx)
            .await?,
    )
}

/// CTO 決議（Q2 × Q12）：清單結束時，期限不足 7 天的 reserved 捐助一律延到 now()+7 天（不縮短；NULL = 不限不動），
/// 通知捐助者去標記已購買 / 已送達，並依新期限重排提醒。回傳受影響的捐助數。
/// 呼叫端已持有清單列鎖，且須放在交易最後：這裡只取 claims 列鎖、之後不再鎖 item，不會與 apply / expire_due 的 item → claim 鎖序成環；
/// 也不能提前鎖 item，否則與 release_pledged 的 錢包 → item 鎖序衝突。
pub async fn grace_on_close(
    tx: &mut Transaction<'_, Postgres>,
    wishlist_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "WITH g AS (
           UPDATE claims c SET expires_at = now() + interval '7 days'
             FROM wishlist_items i
            WHERE i.id = c.item_id AND i.wishlist_id = $1 AND c.status = 'reserved'
              AND c.expires_at IS NOT NULL AND c.expires_at < now() + interval '7 days'
           RETURNING c.id, c.user_id, c.guest_id, c.item_id, c.expires_at),
         n AS (
           INSERT INTO notifications (user_id, guest_id, channel, kind, payload)
           SELECT user_id, guest_id, 'email'::notification_channel, 'claim.list_closed',
                  jsonb_build_object('wishlist_id', $1::uuid, 'item_id', item_id, 'claim_id', id, 'expires_at', expires_at)
             FROM g)
         SELECT id FROM g",
    )
    .bind(wishlist_id)
    .fetch_all(&mut **tx)
    .await?;
    // 獨立語句才看得到上面更新後的 expires_at
    crate::notify::enqueue_purchase_reminders(&mut **tx, &ids).await?;
    Ok(ids.len())
}

/// FR-08：把逾期的 reserved 捐助設為 expired 並回補 qty_claimed，回傳釋放的捐助數。
/// 鎖序同 apply()：先鎖 item（依 id 排序）再動 claim；UPDATE ... WHERE status='reserved' 保證多實例 / 與取消競態時只回補一次。
/// 清單已到 closes_at 但 close_due 還沒轉 closed 的先跳過，等 grace_on_close 給結束寬限（不受 tick 順序 / 多實例影響）。
pub async fn expire_due(pool: &sqlx::PgPool) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM wishlist_items WHERE id IN (SELECT item_id FROM claims WHERE status = 'reserved' AND expires_at <= now())
                   AND NOT EXISTS (SELECT 1 FROM wishlists w WHERE w.id = wishlist_id AND w.status = 'active' AND w.closes_at <= now())
                 ORDER BY id FOR UPDATE").execute(&mut *tx).await?;
    let actx = crate::audit_ctx::current();
    let rows: Vec<(Uuid, i64)> = sqlx::query_as(
        "WITH x AS (
           UPDATE claims c SET status = 'expired', expires_at = NULL
           WHERE c.status = 'reserved' AND c.expires_at <= now()
             AND NOT EXISTS (SELECT 1 FROM wishlist_items i JOIN wishlists w ON w.id = i.wishlist_id
                              WHERE i.id = c.item_id AND w.status = 'active' AND w.closes_at <= now())
           RETURNING c.id, c.item_id, c.qty, c.user_id, c.guest_id),
         r AS (
           UPDATE wishlist_items i SET qty_claimed = i.qty_claimed - s.q
           FROM (SELECT item_id, sum(qty)::int AS q FROM x GROUP BY item_id) s
           WHERE i.id = s.item_id RETURNING i.wishlist_id, i.id),
         a AS (
           INSERT INTO audit_logs (actor_type, action, entity, entity_id, diff, ip, request_id, user_agent)
           SELECT 'system'::actor_type, 'claim.expire', 'claims', id, jsonb_build_object('qty', qty), $1::inet, $2, $3 FROM x),
         -- Q12：通知捐助者；擁有者每個品項一封且不帶捐助者（驚喜安全）。清單已結束也照樣釋出，不重開清單；
         -- 此時沒有人能再認領，捐助者改收「已取消」文案（ended），擁有者不寄「重新開放」
         nd AS (
           INSERT INTO notifications (user_id, guest_id, channel, kind, payload)
           SELECT x.user_id, x.guest_id, 'email'::notification_channel, 'claim.expired',
                  jsonb_build_object('wishlist_id', i.wishlist_id, 'item_id', x.item_id, 'claim_id', x.id,
                                     'ended', w.status IN ('closed', 'archived') OR (w.closes_at IS NOT NULL AND w.closes_at <= now()))
             FROM x JOIN wishlist_items i ON i.id = x.item_id JOIN wishlists w ON w.id = i.wishlist_id),
         nw AS (
           INSERT INTO notifications (user_id, channel, kind, payload)
           SELECT g.uid, 'email'::notification_channel, 'item.reopened', jsonb_build_object('wishlist_id', w.id, 'item_id', r.id)
             FROM r JOIN wishlists w ON w.id = r.wishlist_id
             JOIN LATERAL (SELECT w.owner_id AS uid WHERE w.org_id IS NULL
                           UNION SELECT m.user_id FROM org_members m JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL AND u.blocked_at IS NULL
                            WHERE w.org_id IS NOT NULL AND m.org_id = w.org_id AND m.disabled_at IS NULL AND m.role IN ('owner', 'coordinator')) g ON true
            WHERE w.status = 'active' AND (w.closes_at IS NULL OR w.closes_at > now()))
         SELECT DISTINCT wishlist_id, (SELECT count(*) FROM x) FROM r")
        .bind(actx.ip).bind(actx.request_id).bind(actx.user_agent)
        .fetch_all(&mut *tx).await?;
    for (w, _) in &rows {
        crate::dashboard::notify(&mut *tx, *w).await?;
    }
    tx.commit().await?;
    Ok(rows.first().map_or(0, |r| r.1 as usize))
}
