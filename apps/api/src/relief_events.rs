//! 災害事件：建立、查重、編輯、合併與下架（spec 2026-10-27-org-relief-registration-design）。
//! 鎖序：organizations（FOR SHARE，依 id）→ relief_events（依 id 由小到大）→ wishlists（合併、下架、取消下架皆同）。
use crate::{
    admin::{audit, Staff, MODERATOR},
    error::AppError,
    orgs::{audit_user, member_role, require_role},
    session::CurrentUser,
    validate,
    wishlists::new_slug,
    AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
    Json, Router,
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

type R<T> = Result<T, AppError>;

/// 台灣 22 縣市正式名稱（前端同一份清單，順序固定）
pub const COUNTIES: [&str; 22] = [
    "臺北市",
    "新北市",
    "桃園市",
    "臺中市",
    "臺南市",
    "高雄市",
    "基隆市",
    "新竹市",
    "嘉義市",
    "新竹縣",
    "苗栗縣",
    "彰化縣",
    "南投縣",
    "雲林縣",
    "嘉義縣",
    "屏東縣",
    "宜蘭縣",
    "花蓮縣",
    "臺東縣",
    "澎湖縣",
    "金門縣",
    "連江縣",
];

const HAZARDS: [&str; 5] = ["earthquake", "typhoon", "flood", "fire", "other"];

/// 事件 JSON；欄位固定（前端依此）
pub(crate) const J: &str = "jsonb_build_object('id',id,'slug',slug,'name',name,'hazard_type',hazard_type,'counties',counties,'area_note',area_note,
    'occurred_on',occurred_on,'description',description,'created_by_org',created_by_org,'merged_into',merged_into,
    'moderation_status',moderation_status,'created_at',created_at)";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/orgs/{id}/events", post(create).get(list))
        .route("/relief-events/similar", get(similar))
        .route("/relief-events/{id}", patch(edit))
        .route("/admin/relief-events/{id}/merge", post(merge))
        .route("/admin/relief-events/{id}", patch(moderate))
}

fn check_county(c: &str, pointer: &str) -> R<()> {
    if COUNTIES.contains(&c) {
        Ok(())
    } else {
        Err(AppError::invalid(pointer, "ENUM", "縣市名稱不正確"))
    }
}

fn opt_text(v: &Option<String>, pointer: &str, max: usize) -> R<Option<String>> {
    let Some(s) = v else { return Ok(None) };
    let t = validate::text(s, pointer, true)?;
    if t.chars().count() > max {
        return Err(AppError::invalid(pointer, "LENGTH", "長度超過限制"));
    }
    Ok(Some(t))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewEvent {
    name: String,
    hazard_type: String,
    counties: Vec<String>,
    area_note: Option<String>,
    occurred_on: NaiveDate,
    description: Option<String>,
}

async fn create(
    u: CurrentUser,
    State(st): State<AppState>,
    Path(org): Path<Uuid>,
    Json(b): Json<NewEvent>,
) -> R<(StatusCode, Json<Value>)> {
    require_role(&st.pool, org, u.id, "coordinator").await?;
    // 同一句查詢帶回是否有目前有效的許可（approved 且今天在效期內，與據點上線判斷一致）：無有效許可的組織只能開公益清單，不能建事件頁
    let (verified, has_permit): (bool, bool) = sqlx::query_as(
        "SELECT verification_status = 'verified',
                EXISTS (SELECT 1 FROM org_permits WHERE org_id = organizations.id AND status = 'approved'
                       AND (now() AT TIME ZONE 'Asia/Taipei')::date BETWEEN valid_from AND valid_to)
           FROM organizations WHERE id=$1",
    )
    .bind(org)
    .fetch_one(&st.pool)
    .await?;
    if !verified {
        return Err(AppError::problem(
            403,
            "ORG_NOT_VERIFIED",
            "組織通過審核後才能建立災害事件",
        ));
    }
    if !has_permit {
        return Err(AppError::problem(
            409,
            "PERMIT_REQUIRED",
            "需至少一張目前有效的勸募許可才能建立災害事件",
        ));
    }
    let name = validate::text(&b.name, "/name", false)?;
    if name.is_empty() || name.chars().count() > 80 {
        return Err(AppError::invalid("/name", "LENGTH", "名稱須為 1 至 80 字"));
    }
    if !HAZARDS.contains(&b.hazard_type.as_str()) {
        return Err(AppError::invalid("/hazard_type", "ENUM", "災害類型不正確"));
    }
    if b.counties.is_empty() || b.counties.len() > COUNTIES.len() {
        return Err(AppError::invalid("/counties", "LENGTH", "至少選一個縣市"));
    }
    for c in &b.counties {
        check_county(c, "/counties")?;
    }
    let area = opt_text(&b.area_note, "/area_note", 200)?;
    let desc = opt_text(&b.description, "/description", 2000)?;
    // tx 外計數，429 不被 rollback
    crate::ratelimit::check_pool(&st.pool, &format!("org-event:{}", u.id), 10, 3600).await?;
    let mut tx = st.pool.begin().await?;
    let v: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "WITH e AS (INSERT INTO relief_events (slug,name,hazard_type,counties,area_note,occurred_on,description,created_by_org)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING *) SELECT {J} FROM e")))
        .bind(new_slug()).bind(&name).bind(&b.hazard_type).bind(&b.counties).bind(&area).bind(b.occurred_on).bind(&desc).bind(org)
        .fetch_one(&mut *tx).await?;
    let id: Uuid = v["id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or(AppError::NotFound)?;
    audit_user(
        &mut *tx,
        u.id,
        "relief_event.create",
        "relief_event",
        Some(id),
        json!({"org_id": org}),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(v)))
}

/// 本組織建立的事件，或有本組織據點的事件；不含已被合併者。下架原因只給組織成員看（J 也用於公開端點，不含 reason）
async fn list(
    u: CurrentUser,
    State(st): State<AppState>,
    Path(org): Path<Uuid>,
) -> R<Json<Vec<Value>>> {
    member_role(&st.pool, org, u.id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {J} || jsonb_build_object('moderation_reason', moderation_reason) FROM relief_events WHERE merged_into IS NULL AND (created_by_org = $1
           OR EXISTS (SELECT 1 FROM wishlists w WHERE w.event_id = relief_events.id AND w.org_id = $1)) ORDER BY created_at DESC, id")))
        .bind(org)
        .fetch_all(&st.pool).await?))
}

#[derive(Deserialize)]
struct SimilarQ {
    county: String,
    date: NaiveDate,
}

async fn similar(
    _u: CurrentUser,
    State(st): State<AppState>,
    Query(q): Query<SimilarQ>,
) -> R<Json<Vec<Value>>> {
    check_county(&q.county, "/county")?;
    Ok(Json(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {J} FROM relief_events WHERE $1 = ANY(counties) AND occurred_on BETWEEN $2::date - 7 AND $2::date + 7
           AND merged_into IS NULL AND moderation_status = 'ok' ORDER BY occurred_on DESC, id LIMIT 10")))
        .bind(&q.county).bind(q.date).fetch_all(&st.pool).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    name: Option<String>,
    description: Option<String>,
    area_note: Option<String>,
}

async fn edit(
    u: CurrentUser,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(b): Json<Edit>,
) -> R<Json<Value>> {
    let name = opt_text(&b.name, "/name", 80)?;
    if name.as_deref() == Some("") {
        return Err(AppError::invalid("/name", "LENGTH", "名稱不可為空"));
    }
    let desc = opt_text(&b.description, "/description", 2000)?;
    let area = opt_text(&b.area_note, "/area_note", 200)?;
    let mut tx = st.pool.begin().await?;
    let (owner_org, merged, mod_status): (Uuid, Option<Uuid>, String) =
        sqlx::query_as("SELECT created_by_org, merged_into, moderation_status::text FROM relief_events WHERE id=$1 FOR UPDATE")
            .bind(id).fetch_optional(&mut *tx).await?.ok_or(AppError::NotFound)?;
    // 非建立組織成員也是 403（可附掛據點，但不可改事件）
    match require_role(&mut *tx, owner_org, u.id, "coordinator").await {
        Err(AppError::NotFound) => {
            return Err(AppError::problem(
                403,
                "ORG_ROLE_REQUIRED",
                "僅建立事件的組織可編輯",
            ))
        }
        r => r?,
    };
    if merged.is_some() || mod_status == "hidden" {
        return Err(AppError::problem(
            409,
            "EVENT_NOT_EDITABLE",
            "已合併或下架的事件不可編輯",
        ));
    }
    let v: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "WITH e AS (UPDATE relief_events SET name=COALESCE($2,name), description=COALESCE($3,description), area_note=COALESCE($4,area_note)
           WHERE id=$1 RETURNING *) SELECT {J} FROM e")))
        .bind(id).bind(&name).bind(&desc).bind(&area).fetch_one(&mut *tx).await?;
    audit_user(
        &mut *tx,
        u.id,
        "relief_event.edit",
        "relief_event",
        Some(id),
        json!({"org_id": owner_org}),
    )
    .await?;
    let slugs: Vec<String> = sqlx::query_scalar("SELECT slug FROM wishlists WHERE event_id=$1")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    crate::cdn::purge_wishlists(slugs);
    Ok(Json(v))
}

#[derive(Deserialize)]
struct MergeBody {
    into: Uuid,
}

async fn merge(
    Staff(staff): Staff<MODERATOR>,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(b): Json<MergeBody>,
) -> R<Json<Value>> {
    if b.into == id {
        return Err(AppError::invalid("/into", "SELF", "不可合併到自己"));
    }
    let mut tx = st.pool.begin().await?;
    // 組織先鎖（同 moderate）：許可審核改兩次據點列，第二次要事件 KEY SHARE，不先串行會死結
    sqlx::query("SELECT id FROM organizations WHERE id IN (SELECT org_id FROM wishlists WHERE event_id = ANY($1) AND type = 'relief') ORDER BY id FOR SHARE")
        .bind(vec![id, b.into])
        .fetch_all(&mut *tx)
        .await?;
    // 兩列依 id 由小到大鎖，A→B 與 B→A 同時進來也不會互鎖
    let rows = sqlx::query_as::<_, (Uuid, Option<Uuid>, String)>("SELECT id, merged_into, moderation_status::text FROM relief_events WHERE id = ANY($1) ORDER BY id FOR UPDATE")
        .bind(vec![id, b.into]).fetch_all(&mut *tx).await?;
    if rows.len() != 2 {
        return Err(AppError::NotFound);
    }
    if rows.iter().any(|r| r.1.is_some()) {
        return Err(AppError::invalid("/into", "ALREADY_MERGED", "事件已被合併"));
    }
    if rows.iter().any(|r| r.0 == b.into && r.2 == "hidden") {
        return Err(AppError::invalid(
            "/into",
            "EVENT_HIDDEN",
            "不可合併到已下架的事件",
        ));
    }
    // 換到新事件：舊事件下架留下的暫停標記作廢（新事件未下架，組織可自行恢復），以免日後新事件取消下架時誤恢復
    let slugs: Vec<String> = sqlx::query_scalar(
        "UPDATE wishlists SET event_id=$2, event_paused_at=NULL WHERE event_id=$1 RETURNING slug",
    )
    .bind(id)
    .bind(b.into)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("UPDATE relief_events SET merged_into=$2 WHERE id=$1")
        .bind(id)
        .bind(b.into)
        .execute(&mut *tx)
        .await?;
    audit(
        &mut *tx,
        staff,
        "relief_event.merge",
        "relief_event",
        Some(id),
        json!({"into": b.into, "sites": slugs.len()}),
    )
    .await?;
    let ev = event_slugs(&mut *tx, &[id, b.into]).await?;
    tx.commit().await?;
    crate::cdn::purge_wishlists(slugs);
    crate::cdn::purge_events(ev);
    Ok(Json(json!({"id": id, "merged_into": b.into})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Moderate {
    moderation_status: String,
    moderation_reason: Option<String>,
}

async fn moderate(
    Staff(staff): Staff<MODERATOR>,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(b): Json<Moderate>,
) -> R<Json<Value>> {
    let hide = match b.moderation_status.as_str() {
        "hidden" => true,
        "ok" => false,
        _ => {
            return Err(AppError::invalid(
                "/moderation_status",
                "ENUM",
                "狀態不正確",
            ))
        }
    };
    let reason =
        opt_text(&b.moderation_reason, "/moderation_reason", 500)?.filter(|s| !s.is_empty());
    if hide && reason.is_none() {
        return Err(AppError::invalid(
            "/moderation_reason",
            "REQUIRED",
            "下架須填寫原因",
        ));
    }
    let mut tx = st.pool.begin().await?;
    // 鎖序 organizations → relief_events → wishlists：先鎖住事件下所有據點的組織，與撤銷認證 / 許可審核互斥。
    // 下架也要：本交易改兩次據點列，第二次的外鍵檢查要組織 KEY SHARE；取消下架另有 trigger 重驗組織與許可
    sqlx::query("SELECT id FROM organizations WHERE id IN (SELECT org_id FROM wishlists WHERE event_id = $1 AND type = 'relief') ORDER BY id FOR SHARE")
        .bind(id).fetch_all(&mut *tx).await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM relief_events WHERE id=$1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;
    sqlx::query("UPDATE relief_events SET moderation_status=$2::moderation_status, moderation_reason=$3 WHERE id=$1")
        .bind(id).bind(&b.moderation_status).bind(if hide { reason.clone() } else { None }).execute(&mut *tx).await?;
    // 只暫停仍 active 的據點並標記 event_paused_at；已暫停 / 已關閉的不重複通知，取消下架時也不恢復
    let paused: Vec<(String, Uuid, Option<Uuid>)> = if hide {
        sqlx::query_as("UPDATE wishlists SET site_status='paused', event_paused_at=now() WHERE event_id=$1 AND type='relief' AND status='active' AND site_status IS DISTINCT FROM 'paused' AND site_status IS DISTINCT FROM 'closed' RETURNING slug::text, id, org_id").bind(id).fetch_all(&mut *tx).await?
    } else {
        vec![]
    };
    // 取消下架：恢復因下架而暫停、仍暫停中、組織仍 verified、許可仍核准且在效期內（台北日期）的據點。
    // 條件與 trigger wishlists_relief_publish 相同，先在 SQL 濾掉會被擋的列，不讓整筆交易失敗
    let restored: Vec<(String, Uuid, Option<Uuid>)> = if hide {
        vec![]
    } else {
        sqlx::query_as(
            "UPDATE wishlists w SET site_status='active', event_paused_at=NULL
               FROM organizations o, org_permits p
              WHERE w.event_id=$1 AND w.type='relief' AND w.event_paused_at IS NOT NULL
                AND w.status='active' AND w.site_status='paused' AND w.deleted_at IS NULL
                AND o.id=w.org_id AND o.verification_status='verified'
                AND p.id=w.permit_id AND p.org_id=w.org_id AND p.status='approved'
                AND (now() AT TIME ZONE 'Asia/Taipei')::date BETWEEN p.valid_from AND p.valid_to
             RETURNING w.slug::text, w.id, w.org_id",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?
    };
    if !hide {
        // 其餘維持暫停、標記清除（比照 org_admin::restore）；唯獨等待恢復認證的草稿據點（revoke_paused_at）保留，
        // 由 restore 在事件已恢復時一併恢復營運
        sqlx::query("UPDATE wishlists SET event_paused_at=NULL WHERE event_id=$1 AND event_paused_at IS NOT NULL AND revoke_paused_at IS NULL")
            .bind(id).execute(&mut *tx).await?;
    }
    let slugs: Vec<String> = paused.iter().map(|p| p.0.clone()).collect();
    if !paused.is_empty() {
        let ids: Vec<Uuid> = paused.iter().map(|p| p.1).collect();
        crate::notify::enqueue_site_paused(&mut *tx, &ids).await?;
    }
    // 通知各組織的管理者：下架（org.event_hidden）或恢復（org.event_restored，帶恢復數）
    let changed = if hide { &paused } else { &restored };
    if !changed.is_empty() {
        let title: String = sqlx::query_scalar("SELECT name FROM relief_events WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let mut orgs_seen: Vec<Uuid> = changed.iter().filter_map(|p| p.2).collect();
        orgs_seen.sort();
        orgs_seen.dedup();
        let names: std::collections::HashMap<Uuid, String> =
            sqlx::query_as("SELECT id, display_name FROM organizations WHERE id = ANY($1)")
                .bind(&orgs_seen)
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .collect();
        for o in orgs_seen {
            let dn = names.get(&o).cloned().unwrap_or_default();
            let (kind, payload) = if hide {
                (
                    "org.event_hidden",
                    json!({"org_id": o, "display_name": dn, "event_title": title, "reason": reason}),
                )
            } else {
                let n = changed.iter().filter(|p| p.2 == Some(o)).count();
                (
                    "org.event_restored",
                    json!({"org_id": o, "display_name": dn, "event_title": title, "restored": n}),
                )
            };
            crate::notify::enqueue_org_owners(&mut *tx, o, kind, payload).await?;
        }
    }
    audit(
        &mut *tx,
        staff,
        "relief_event.moderate",
        "relief_event",
        Some(id),
        json!({"status": b.moderation_status, "reason": reason, "paused": slugs.len(), "restored": restored.len()}),
    )
    .await?;
    // 上下架都會改變公開頁的事件名稱 / 連結：所有上線據點一併推進 updated_at（ETag 依此）並清快取，不只剛暫停的
    let touched: Vec<String> = sqlx::query_scalar("UPDATE wishlists SET updated_at=now() WHERE event_id=$1 AND type='relief' AND status='active' RETURNING slug::text")
        .bind(id).fetch_all(&mut *tx).await?;
    let ev = event_slugs(&mut *tx, &[id]).await?;
    // 下架暫停 / 取消下架恢復了據點，所屬組織頁（只列上線據點）也要清；恢復的據點已在 touched 內
    let orgs: Vec<String> = if hide || !restored.is_empty() {
        sqlx::query_scalar("SELECT DISTINCT o.slug::text FROM organizations o JOIN wishlists w ON w.org_id = o.id WHERE w.event_id = $1 AND w.type = 'relief'")
            .bind(id).fetch_all(&mut *tx).await?
    } else {
        vec![]
    };
    tx.commit().await?;
    crate::cdn::purge_wishlists(touched);
    crate::cdn::purge_events(ev);
    orgs.into_iter().for_each(crate::cdn::purge_org);
    Ok(Json(
        json!({"id": id, "moderation_status": b.moderation_status}),
    ))
}

/// 事件公開 URL 要清除的 slug
pub(crate) async fn event_slugs<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    ids: &[Uuid],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT slug::text FROM relief_events WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(ex)
        .await
}

/// 許可過期（台北日期）的上線據點暫停，並通知該許可所屬組織的 owner 與 coordinator（每組織每許可一封：只對本次剛暫停的據點發，之後不再命中）。
pub async fn permit_expiry_tick(pool: &sqlx::PgPool) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(String, Uuid, Uuid)> = sqlx::query_as(
        "WITH p AS (UPDATE wishlists w SET site_status = 'paused' FROM org_permits pm
                     WHERE pm.id = w.permit_id AND w.type = 'relief' AND w.status = 'active' AND w.site_status = 'active'
                       AND (now() AT TIME ZONE 'Asia/Taipei')::date > pm.valid_to
                 RETURNING w.slug::text AS slug, w.event_id, w.org_id, w.permit_id, w.id),
              n AS (INSERT INTO notifications (user_id, channel, kind, payload)
                    SELECT m.user_id, 'email'::notification_channel, 'org.permit_expired',
                           jsonb_build_object('org_id', o.id, 'display_name', o.display_name, 'permit_no', pm.permit_no)
                      FROM (SELECT DISTINCT org_id, permit_id FROM p) d
                      JOIN organizations o ON o.id = d.org_id JOIN org_permits pm ON pm.id = d.permit_id
                      JOIN org_members m ON m.org_id = o.id AND m.role IN ('owner', 'coordinator') AND m.disabled_at IS NULL
                      JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL)
         SELECT slug, event_id, id FROM p")
        .fetch_all(&mut *tx).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    // 同交易通知進行中的捐助者：這批據點之後不再命中，交易外寄失敗就永遠補不回來
    let site_ids: Vec<Uuid> = rows.iter().map(|r| r.2).collect();
    crate::notify::enqueue_site_paused(&mut *tx, &site_ids).await?;
    tx.commit().await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.1).collect();
    let ev = event_slugs(pool, &ids).await?;
    let n = rows.len();
    crate::cdn::purge_wishlists(rows.into_iter().map(|r| r.0.trim().to_string()).collect());
    crate::cdn::purge_events(ev);
    Ok(n)
}

/// 許可到期前 14 / 7 天（台北日期）提醒 owner 與 coordinator：只對仍有未結束據點使用、且組織沒有更晚到期的已核准許可的情況發。
/// 以 reminded_days 條件式 UPDATE 認領門檻（同一語句寫通知），重跑 / 多實例不重發。
pub async fn permit_reminder_tick(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    let r = sqlx::query(
        "WITH c AS (UPDATE org_permits pm
                       SET reminded_days = CASE WHEN pm.valid_to - t.today <= 7 THEN 7 ELSE 14 END
                      FROM organizations o, (SELECT (now() AT TIME ZONE 'Asia/Taipei')::date AS today) t
                     WHERE o.id = pm.org_id AND o.verification_status = 'verified'
                       AND pm.status = 'approved' AND pm.valid_to BETWEEN t.today AND t.today + 14
                       AND (pm.reminded_days IS NULL OR pm.reminded_days > CASE WHEN pm.valid_to - t.today <= 7 THEN 7 ELSE 14 END)
                       AND EXISTS (SELECT 1 FROM wishlists w WHERE w.permit_id = pm.id AND w.type = 'relief'
                                    AND w.status <> 'closed' AND w.deleted_at IS NULL)
                       AND NOT EXISTS (SELECT 1 FROM org_permits n WHERE n.org_id = pm.org_id AND n.status = 'approved' AND n.valid_to > pm.valid_to)
                 RETURNING pm.id, pm.org_id, pm.permit_no, pm.valid_to, pm.reminded_days, o.display_name)
         INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT m.user_id, 'email'::notification_channel, 'org.permit_expiring',
                jsonb_build_object('org_id', c.org_id, 'display_name', c.display_name, 'permit_no', c.permit_no,
                                   'valid_to', c.valid_to, 'days', c.reminded_days)
           FROM c JOIN org_members m ON m.org_id = c.org_id AND m.role IN ('owner', 'coordinator') AND m.disabled_at IS NULL
           JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL")
        .execute(pool).await?;
    Ok(r.rows_affected())
}

/// 每小時檢查一次許可到期
pub fn spawn_permit_expiry(pool: sqlx::PgPool) {
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            t.tick().await;
            if let Err(e) = permit_expiry_tick(&pool).await {
                tracing::error!(error = %e, "permit_expiry_tick");
            }
            if let Err(e) = permit_reminder_tick(&pool).await {
                tracing::error!(error = %e, "permit_reminder_tick");
            }
        }
    });
}
