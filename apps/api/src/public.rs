//! GET /public/wishlists/{slug}（契約第 5 章；訪客視角，可被 CDN 快取，只出 public 內容）
//! GET /public/status（前端維護橫幅用：唯讀旗標、功能開關與生效中的系統公告，可被 CDN 快取 30 秒）
//! GET /restricted/wishlists/{slug}（好友 / 指定 / 擁有者，依 ws_session，永遠 no-store）
use crate::{error::AppError, AppState};
use axum::{
    extract::{Path, State},
    http::{header, request::Parts, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use std::collections::HashMap;
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/public/status", get(status))
        .route("/public/wishlists", get(explore))
        .route("/public/wishlists/{slug}", get(wishlist))
        .route("/restricted/wishlists/{slug}", get(restricted))
        .route("/public/relief-events", get(relief::events))
        .route("/public/relief-events/{slug}", get(relief::event))
        .route("/public/orgs/{slug}", get(relief::org))
}

/// 唯讀維護中就讓前端先掛橫幅，訪客不必填完表單才被 503 擋下。
async fn status(State(st): State<AppState>) -> Result<Response, AppError> {
    let read_only = crate::flags::read_only(&st.pool).await?;
    let cfg = crate::config::get();
    // 儲值可用的付款方式（設定是靜態的，可隨 CDN 快取）；未設綠界憑證則為空
    let topup_methods: Vec<&str> = cfg.ecpay.as_ref().map_or(vec![], |e| {
        let mut m = vec![];
        if e.card_enabled {
            m.push("card");
        }
        m.extend(["cvs_code", "cvs_barcode", "atm"]);
        m
    });
    let notices = active_notices(&st.pool).await?;
    Ok((
        [(header::CACHE_CONTROL, "public, max-age=30")],
        Json(json!({ "read_only": read_only, "orgs_enabled": cfg.orgs_enabled, "charity_lists_enabled": cfg.charity_lists(), "topup_methods": topup_methods, "notices": notices })),
    )
        .into_response())
}

/// 生效中的系統公告（#96）：嚴重度高者優先，最多 5 則。micro_cache 開時程序內快取 10 秒
/// （/public/status 原本靠旗標快取不碰 DB；公告新增/停用晚 10 秒生效可接受，CDN 本來就快取 30 秒）。
async fn active_notices(pool: &sqlx::PgPool) -> Result<Value, sqlx::Error> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let cache = crate::config::get().micro_cache;
    if let (true, Some((at, v))) = (cache, CACHE.lock().unwrap().as_ref()) {
        if at.elapsed() < Duration::from_secs(10) {
            return Ok(v.clone());
        }
    }
    let (notices,): (Value,) = sqlx::query_as(
        "SELECT COALESCE(jsonb_agg(n ORDER BY lv DESC, starts_at DESC), '[]'::jsonb) FROM (
           SELECT level AS lv, starts_at, jsonb_build_object('id', id, 'title', title, 'body', body, 'level', level,
                    'locale', locale, 'starts_at', starts_at, 'ends_at', ends_at) AS n
           FROM system_notices
           WHERE disabled_at IS NULL AND starts_at <= now() AND (ends_at IS NULL OR ends_at > now())
           ORDER BY level DESC, starts_at DESC LIMIT 5) t")
        .fetch_one(pool)
        .await?;
    if cache {
        *CACHE.lock().unwrap() = Some((Instant::now(), notices.clone()));
    }
    Ok(notices)
}

const EXPLORE_PAGE: i64 = 24;

#[derive(serde::Deserialize)]
struct ExploreQ {
    page: Option<i64>,
    r#type: Option<String>,
}

type ExploreRow = (
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
    i64,
);

/// GET /public/wishlists?page=&type=：探索頁，列出所有人的公開清單（訪客可看；不讀 cookie，可被 CDN 快取）。
/// 條件與 `servable` 一致再加：有品項、未結束、未驚喜鎖定、擁有者正常；組織的公益清單（無事件）也列，改帶 `org`、`owner` 為 null。
/// ponytail: OFFSET 分頁（page 上限 100），清單到數萬筆再改 keyset；清單被收緊時探索頁最多殘留約一分鐘的快取卡片，點進去仍是 403/404。
async fn explore(
    State(st): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<ExploreQ>,
) -> Result<Response, AppError> {
    let page = q.page.unwrap_or(1).clamp(1, 100);
    let ty: Option<&'static str> = match q.r#type.as_deref() {
        None | Some("") => None,
        Some("registry") => Some("registry"),
        Some("relief") => Some("relief"),
        _ => {
            return Err(AppError::invalid(
                "/type",
                "ENUM",
                "type 必須是 registry / relief",
            ))
        }
    };
    // 探索頁對所有訪客都一樣（不讀 cookie）：程序內快取與 CDN 的 s-maxage 同為 10 秒，
    // 沒有 CDN 擋在前面（或 CDN 未命中）時，同一頁 10 秒內只查一次 DB。
    let body = explore_cache::get_or(page, ty, || explore_body(&st, page, ty)).await?;
    Ok((
        [
            (
                header::CACHE_CONTROL,
                "public, s-maxage=10, stale-while-revalidate=60",
            ),
            (header::CONTENT_TYPE, "application/json"),
        ],
        body,
    )
        .into_response())
}

mod explore_cache {
    use axum::body::Bytes;
    use std::{
        collections::HashMap,
        sync::Mutex,
        time::{Duration, Instant},
    };
    type Key = (i64, Option<&'static str>);
    static CACHE: Mutex<Option<HashMap<Key, (Instant, Bytes)>>> = Mutex::new(None);

    pub async fn get_or<F, Fut, E>(page: i64, ty: Option<&'static str>, f: F) -> Result<Bytes, E>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Bytes, E>>,
    {
        let ttl = Duration::from_secs(10);
        if !crate::config::get().micro_cache {
            return f().await;
        }
        let key = (page, ty);
        if let Some((at, b)) = CACHE
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .get(&key)
        {
            if at.elapsed() < ttl {
                return Ok(b.clone());
            }
        }
        let b = f().await?;
        let mut g = CACHE.lock().unwrap();
        let m = g.get_or_insert_with(HashMap::new);
        m.retain(|_, (at, _)| at.elapsed() < ttl); // 鍵最多 100 頁 × 3 種，順手清掉過期的
        m.insert(key, (Instant::now(), b.clone()));
        Ok(b)
    }
}

async fn explore_body(
    st: &AppState,
    page: i64,
    ty: Option<&'static str>,
) -> Result<axum::body::Bytes, AppError> {
    let rows: Vec<ExploreRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT w.slug::text, w.title, w.type::text, w.cover_image_key, w.cover_image_status::text, w.cover_preset, w.event_date,
                CASE WHEN w.org_id IS NULL THEN o.display_name END, CASE WHEN w.org_id IS NULL THEN o.handle END,
                g.display_name, g.slug::text,
                (SELECT count(*) FROM wishlist_items i WHERE i.wishlist_id = w.id AND i.deleted_at IS NULL AND i.funding_mode <> 'support'),  -- 與分享頁 noindex 判斷同口徑（sitemap 依此篩）
                (SELECT COALESCE(sum({claimed}), 0)::bigint FROM wishlist_items i WHERE i.wishlist_id = w.id AND i.deleted_at IS NULL),
                (SELECT COALESCE(sum({needed}), 0)::bigint FROM wishlist_items i WHERE i.wishlist_id = w.id AND i.deleted_at IS NULL)
         FROM wishlists w JOIN users o ON o.id = w.owner_id LEFT JOIN organizations g ON g.id = w.org_id
         WHERE w.visibility = 'public' AND w.status = 'active' AND w.deleted_at IS NULL AND w.moderation_status = 'ok'
           AND (w.org_id IS NOT NULL OR (o.deleted_at IS NULL AND o.blocked_at IS NULL))   -- 組織清單不看建立者帳號狀態（#253）
           AND (w.closes_at IS NULL OR w.closes_at > now())
           AND w.slug::text NOT LIKE 'demo%'   -- 範例清單（db/seed/demo.sql）不上探索頁
           AND (w.type <> 'relief' OR (w.event_id IS NULL AND {live}))   -- 救災據點（有事件）只走 /public/relief-events；公益清單要組織仍 verified 且上線
           AND NOT surprise_locked(w.surprise_mode, w.event_date)
           AND ($1::text IS NULL OR w.type::text = $1)
           AND EXISTS (SELECT 1 FROM wishlist_items i WHERE i.wishlist_id = w.id AND i.deleted_at IS NULL)
         ORDER BY w.created_at DESC, w.id DESC LIMIT $2 OFFSET $3", claimed = crate::wishlists::CLAIMED_SQL, needed = crate::wishlists::NEEDED_SQL, live = LIVE_SITE)))
        .bind(ty).bind(EXPLORE_PAGE + 1).bind((page - 1) * EXPLORE_PAGE).fetch_all(&st.pool).await?;
    let more = rows.len() as i64 > EXPLORE_PAGE;
    let wishlists: Vec<Value> = rows.into_iter().take(EXPLORE_PAGE as usize).map(|(slug, title, ty, ck, cs, cp, ev, on, oh, gn, gs, n, got, need)| json!({
        "slug": slug, "title": title, "type": ty, "cover_image_url": image_url(ck.as_deref(), &cs), "cover_preset": cp, "event_date": ev,
        // 組織清單不露出建立者：owner 為 null、改帶 org
        "owner": on.map(|n| json!({ "display_name": n, "handle": oh })), "org": gn.map(|n| json!({ "name": n, "slug": gs })), "item_count": n, "completion_pct": crate::wishlists::completion_pct(got, need) })).collect();
    Ok(serde_json::to_vec(
        &json!({ "wishlists": wishlists, "next_page": more.then_some(page + 1) }),
    )
    .expect("serialize explore")
    .into())
}

pub fn image_url(key: Option<&str>, status: &str) -> Option<String> {
    key.filter(|_| status == "ready")
        .map(|k| crate::uploads::S3::get().public_url(k))
}

#[derive(FromRow)]
struct W {
    id: Uuid,
    slug: String,
    r#type: String,
    status: String,
    visibility: String,
    moderation: String,
    title: String,
    description: Option<String>,
    cover_image_key: Option<String>,
    cover_image_status: String,
    cover_preset: Option<String>,
    event_date: Option<NaiveDate>,
    closes_at: Option<DateTime<Utc>>,
    show_claimer_names: bool,
    surprise_mode: bool,
    owner_id: Uuid,
    owner_name: String,
    locked: bool,
    updated_at: DateTime<Utc>,
    /// 含支持品項（公開回應不出 ETag）
    has_support: bool,
}

#[derive(FromRow)]
struct It {
    id: Uuid,
    title: String,
    brand: Option<String>,
    spec: Option<String>,
    image_key: Option<String>,
    image_status: String,
    product_url: Option<String>,
    unit_price_amount: Option<i64>,
    price_snapshot_amount: Option<i64>,
    priority: String,
    funding_mode: String,
    qty_needed: i32,
    qty_claimed: i32,
    target_points: Option<i64>,
    pledged_points: i64,
    funding_status: Option<String>,
    display_status: Option<String>,
    funding_deadline: Option<DateTime<Utc>>,
    category: Option<String>,
    urgency: Option<String>,
    supporter_count: Option<i64>,
}

/// 可被 CDN 快取的路徑：**不讀 cookie**，只會回 public 清單內容；
/// 受限清單（friends / selected / private）在這裡一律以匿名身分判斷 → 只會得到不含清單內容的 403 / 404。
/// 這樣即使 Cloudflare 被設成強制快取這個路徑，也只可能快取到公開資料或空的門檻回應。
async fn wishlist(
    State(st): State<AppState>,
    Path(slug): Path<String>,
    parts: Parts,
) -> Result<Response, AppError> {
    render(&st, &slug, None, &parts).await
}

/// 受限清單內容：依 ws_session 判斷，任何清單都回 private, no-store（不走 CDN 快取）。
async fn restricted(
    State(st): State<AppState>,
    Path(slug): Path<String>,
    parts: Parts,
) -> Result<Response, AppError> {
    let viewer = crate::access::viewer(&parts, &st).await?;
    render(&st, &slug, Some(viewer), &parts).await
}

/// who = None：公開（可快取）路徑，匿名判斷；Some(登入者)：受限路徑。
async fn render(
    st: &AppState,
    slug: &str,
    who: Option<Option<Uuid>>,
    parts: &Parts,
) -> Result<Response, AppError> {
    if !crate::validate::slug_ok(slug) {
        return Err(AppError::NotFound);
    }
    let w: W = sqlx::query_as(
        "SELECT w.id, w.slug::text AS slug, w.type::text AS type, w.status::text AS status, w.visibility::text AS visibility,
                w.moderation_status::text AS moderation, w.title, w.description, w.cover_image_key,
                w.cover_image_status::text AS cover_image_status, w.cover_preset, w.event_date, w.closes_at, w.show_claimer_names, w.surprise_mode,
                w.owner_id, u.display_name AS owner_name,
                surprise_locked(w.surprise_mode, w.event_date) AS locked,
                GREATEST(w.updated_at, COALESCE((SELECT max(updated_at) FROM wishlist_items WHERE wishlist_id = w.id), w.updated_at),
                         COALESCE((SELECT updated_at FROM organizations WHERE id = w.org_id), w.updated_at)) AS updated_at,
                EXISTS (SELECT 1 FROM wishlist_items WHERE wishlist_id = w.id AND deleted_at IS NULL AND funding_mode = 'support') AS has_support
         FROM wishlists w JOIN users u ON u.id = w.owner_id
         WHERE w.slug = $1::bpchar AND w.deleted_at IS NULL AND (w.org_id IS NOT NULL OR u.blocked_at IS NULL)")
        .bind(slug).fetch_optional(&st.pool).await?.ok_or(AppError::NotFound)?;
    if w.status == "draft" || w.status == "archived" {
        return Err(AppError::NotFound);
    }
    let viewer = who.flatten();
    crate::access::check_wishlist(
        &st.pool,
        &crate::access::ListAccess {
            wishlist_id: w.id,
            owner_id: w.owner_id,
            visibility: &w.visibility,
        },
        viewer,
    )
    .await?;
    if w.moderation == "hidden" {
        return Err(AppError::WishlistRemoved);
    }

    // 只有公開路徑上的 public 可被共用快取；受限路徑一律 no-store、不出 ETag（依觀看者而異）
    let restricted = who.is_some() || w.visibility != "public";
    // 含支持品項的公開清單：不出 ETag、不做 304，靠 10 秒自然過期（先判斷、不讀 cookie）
    let has_support = !restricted && w.has_support;
    let cache = [(
        header::CACHE_CONTROL,
        if restricted {
            "private, no-store"
        } else if has_support {
            "public, s-maxage=10"
        } else {
            "public, s-maxage=10, stale-while-revalidate=60"
        }
        .to_string(),
    )];

    let items: Vec<It> = sqlx::query_as(
        sqlx::AssertSqlSafe(format!("SELECT i.id, i.title, i.brand, i.spec, i.image_key, i.image_status::text AS image_status, i.product_url, i.unit_price_amount, i.price_snapshot_amount,
                i.priority::text AS priority, i.funding_mode::text AS funding_mode, i.qty_needed, i.qty_claimed,
                i.target_points, i.pledged_points, i.funding_status::text AS funding_status, ({}) AS display_status, i.funding_deadline, i.category, i.urgency,
                CASE WHEN $2 OR i.funding_mode = 'support' THEN NULL
                     WHEN i.funding_mode = 'crowdfund' THEN (SELECT count(DISTINCT c.user_id) FROM contributions c WHERE c.item_id = i.id AND c.status IN ('pledged', 'captured'))
                     ELSE (SELECT count(DISTINCT COALESCE(c.user_id, c.id)) FROM claims c WHERE c.item_id = i.id AND c.status IN ('reserved', 'purchased', 'delivered')) END AS supporter_count
         FROM wishlist_items i LEFT JOIN purchase_orders po ON po.item_id = i.id
         WHERE i.wishlist_id = $1 AND i.deleted_at IS NULL ORDER BY i.sort_order, i.id", crate::points::DISPLAY_STATUS_SQL)))
        .bind(w.id).bind(w.locked).fetch_all(&st.pool).await?;

    let support_ids: Vec<Uuid> = items
        .iter()
        .filter(|i| i.funding_mode == "support")
        .map(|i| i.id)
        .collect();
    let mut support = if support_ids.is_empty() {
        HashMap::new()
    } else {
        crate::support::summaries(&st.pool, &support_ids).await?
    };

    // 驚喜鎖定期間無論 show_claimer_names 為何一律不輸出（伺服器端強制）
    let visible = w.show_claimer_names && !w.locked;
    let mut claimers: HashMap<Uuid, Vec<Value>> = HashMap::new();
    if visible {
        let rows: Vec<(Uuid, String, bool, i64)> = sqlx::query_as(
            // 顯示真名：非匿名，且 public / 舊訪客認捐（visibility NULL）/ 本人 / friends 級且觀看者是好友。
            // 公開路徑 $2 = NULL → 只剩 public，回應可被共用快取。
            "SELECT item_id, CASE WHEN s THEN claimer_name ELSE '匿名' END AS n, NOT s AS anon, sum(qty)::bigint
             FROM (SELECT c.item_id, c.claimer_name, c.qty, c.created_at,
                          (NOT c.is_anonymous AND (c.visibility IS NULL OR c.visibility = 'public' OR ($2::uuid IS NOT NULL AND (c.user_id = $2
                            OR (c.visibility = 'friends' AND EXISTS (SELECT 1 FROM friendships f WHERE f.user_a = LEAST(c.user_id, $2) AND f.user_b = GREATEST(c.user_id, $2))))))) AS s
                   FROM claims c JOIN wishlist_items i ON i.id = c.item_id
                   WHERE i.wishlist_id = $1 AND i.deleted_at IS NULL AND c.status IN ('reserved','purchased','delivered')) t
             GROUP BY item_id, n, anon ORDER BY min(created_at)")
            .bind(w.id).bind(who.flatten()).fetch_all(&st.pool).await?;
        for (item, name, anon, qty) in rows {
            claimers
                .entry(item)
                .or_default()
                .push(json!({ "display_name": name, "qty": qty, "anonymous": anon }));
        }
    }

    // 眾籌捐贈者：同一位（同 user 且非匿名）合併成一筆；匿名者各自一筆、一律「匿名朋友」。只算 pledged / captured。
    // 與 claimers 同一道閘：show_claimer_names 且未驚喜鎖定才輸出。
    let mut contributors: HashMap<Uuid, Vec<Value>> = HashMap::new();
    if visible {
        // 逐筆套可見度後才合併：看不到真名的（規則同上）視同匿名，不併入具名總額
        let rows: Vec<(Uuid, Uuid, bool, String, i64)> = sqlx::query_as(
            "SELECT c.item_id, c.user_id,
                    NOT (NOT c.is_anonymous AND (c.visibility = 'public' OR ($2::uuid IS NOT NULL AND (c.user_id = $2
                      OR (c.visibility = 'friends' AND EXISTS (SELECT 1 FROM friendships f WHERE f.user_a = LEAST(c.user_id, $2) AND f.user_b = GREATEST(c.user_id, $2))))))),
                    c.donor_name, c.points FROM contributions c JOIN wishlist_items i ON i.id = c.item_id
             WHERE i.wishlist_id = $1 AND i.deleted_at IS NULL AND c.status IN ('pledged', 'captured') ORDER BY c.created_at, c.id")
            .bind(w.id).bind(who.flatten()).fetch_all(&st.pool).await?;
        let mut merged: HashMap<(Uuid, Uuid), usize> = HashMap::new(); // (item, user) -> 該品項 contributors 的索引（僅非匿名）
        for (item, user, anon, name, points) in rows {
            let list = contributors.entry(item).or_default();
            if anon {
                list.push(
                    json!({ "display_name": "匿名朋友", "points": points, "anonymous": true }),
                );
                continue;
            }
            match merged.get(&(item, user)) {
                Some(&k) => {
                    list[k]["points"] = json!(list[k]["points"].as_i64().unwrap_or(0) + points)
                }
                None => {
                    merged.insert((item, user), list.len());
                    list.push(
                        json!({ "display_name": name, "points": points, "anonymous": false }),
                    );
                }
            }
        }
    }

    // 完成度：數量型 = qty_claimed/qty_needed；眾籌型達標（funded / fulfilled）算 1/1（見 wishlists::units）
    let (mut total, mut got, mut fulfilled, mut counted) = (0i64, 0i64, 0usize, 0usize);
    for i in &items {
        let (c, n) = crate::wishlists::units(
            &i.funding_mode,
            i.qty_needed,
            i.qty_claimed,
            i.funding_status.as_deref(),
        );
        if n == 0 {
            continue; // 支持品項不計入
        }
        counted += 1;
        total += n;
        got += c;
        if c >= n {
            fulfilled += 1;
        }
    }
    let pct = crate::wishlists::completion_pct;
    let item_json: Vec<Value> = items.iter().map(|i| {
        let cf = i.funding_mode == "crowdfund";
        let funded = matches!(i.funding_status.as_deref(), Some("funded" | "fulfilled"));
        let mut v = json!({
            "id": i.id, "title": i.title, "brand": i.brand, "spec": i.spec,
            "image_url": image_url(i.image_key.as_deref(), &i.image_status),
            "product_url": i.product_url, "unit_price_amount": i.unit_price_amount, "price_snapshot_amount": i.price_snapshot_amount, "priority": i.priority,
            "category": i.category, "urgency": i.urgency,
            "funding_mode": i.funding_mode, "qty_needed": i.qty_needed, "qty_claimed": i.qty_claimed,
            "qty_remaining": i.qty_needed - i.qty_claimed, "is_fully_claimed": if cf { funded } else { i.qty_claimed >= i.qty_needed },
            "target_points": i.target_points, "pledged_points": cf.then_some(i.pledged_points),
            "remaining_points": i.target_points.filter(|_| cf).map(|t| (t - i.pledged_points).max(0)),
            "funding_status": i.funding_status, "display_status": i.display_status, "funding_deadline": i.funding_deadline,
            "progress_percent": if cf { pct(i.pledged_points, i.target_points.unwrap_or(0)) } else { pct(i.qty_claimed as i64, i.qty_needed as i64) },
        });
        if let Some(sp) = support.remove(&i.id) {
            v["support"] = sp;
        } else {
            v["supporter_count"] = json!(i.supporter_count);
            if visible {
                v["claimers"] = json!(claimers.remove(&i.id).unwrap_or_default());
                if cf { v["contributors"] = json!(contributors.remove(&i.id).unwrap_or_default()); }
            }
        }
        v
    }).collect();

    let mut body = json!({
        "slug": w.slug, "visibility": w.visibility, "type": w.r#type, "status": w.status, "title": w.title, "description": w.description,
        "cover_image_url": image_url(w.cover_image_key.as_deref(), &w.cover_image_status),
        "cover_preset": w.cover_preset,
        "event_date": w.event_date, "closes_at": w.closes_at, "id": w.id,
        // 救災據點是組織的，不曝露建立者個人資料（改顯示 org）
        "owner": if w.r#type == "relief" { Value::Null } else { json!({ "id": w.owner_id, "display_name": w.owner_name }) },
        "surprise_mode": w.surprise_mode, "surprise_locked": w.locked, "claimers_visible": visible,
        "completion": { "item_count": counted, "fulfilled_count": fulfilled, "completion_pct": pct(got, total) },
        "items": item_json, "updated_at": w.updated_at,
    });
    if w.r#type == "relief" {
        relief::extend_site(&st.pool, w.id, &mut body).await?;
    }
    if restricted || has_support {
        return Ok((cache, Json(body)).into_response());
    }
    // ETag 取回應內容的雜湊：捐助者改可見度 / 刪帳號、擁有者改名、事件改名都不會動清單 updated_at
    let body = body.to_string();
    let etag = format!("\"w-{}\"", hex::encode(Sha256::digest(&body)));
    if parts
        .headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok((StatusCode::NOT_MODIFIED, cache, [(header::ETAG, etag)]).into_response());
    }
    let json_type = [(header::CONTENT_TYPE, "application/json")];
    Ok((cache, [(header::ETAG, etag)], json_type, body).into_response())
}

// ---------- 救災：事件 / 組織公開頁（皆不讀 cookie，可被 CDN 快取） ----------
/// 公開可見的據點：上線、public、據點狀態 active、未下架、許可未過期（不等每小時 tick 暫停）
macro_rules! live_site {
    () => {
        "w.type = 'relief' AND w.status = 'active' AND w.visibility = 'public' AND w.site_status = 'active'
        AND w.deleted_at IS NULL AND w.moderation_status = 'ok'
        AND EXISTS (SELECT 1 FROM organizations vo WHERE vo.id = w.org_id AND vo.verification_status = 'verified')
        AND NOT EXISTS (SELECT 1 FROM org_permits vp WHERE vp.id = w.permit_id AND (now() AT TIME ZONE 'Asia/Taipei')::date > vp.valid_to)"
    };
}
pub(crate) use live_site;
pub(crate) const LIVE_SITE: &str = live_site!();

mod relief {
    use super::*;
    use axum::extract::Query;

    const CACHE: [(header::HeaderName, &str); 1] = [(
        header::CACHE_CONTROL,
        "public, s-maxage=10, stale-while-revalidate=60",
    )];
    const EVENTS_PAGE: i64 = 20;
    /// relief 清單頁多帶組織 / 事件 / 據點資訊
    pub async fn extend_site(
        pool: &sqlx::PgPool,
        id: Uuid,
        body: &mut Value,
    ) -> Result<(), AppError> {
        let v: Value = sqlx::query_scalar(
            // 聯絡方式與許可公開給捐助者（資訊透明）；組織資料與 permit 變動會反映在回應內容（ETag 取內容雜湊）
            "SELECT jsonb_build_object('org', jsonb_build_object('slug', o.slug, 'display_name', o.display_name, 'verified', o.verification_status = 'verified',
                           'public_email', o.public_email, 'public_phone', o.public_phone, 'logo_key', o.logo_key),
                    'permit', CASE WHEN p.id IS NULL THEN NULL ELSE jsonb_build_object('permit_no', p.permit_no, 'valid_from', p.valid_from, 'valid_to', p.valid_to) END,
                    'site_address', w.site_address, 'site_status', w.site_status)
               FROM wishlists w JOIN organizations o ON o.id = w.org_id
               LEFT JOIN org_permits p ON p.id = w.permit_id AND p.status = 'approved'
              WHERE w.id = $1")
            .bind(id).fetch_one(pool).await?;
        // 事件：已合併就沿 merged_into 走到最終事件（最多 10 跳）；下架 / 找不到為 null
        let event: Option<Value> = sqlx::query_scalar(
            "WITH RECURSIVE c AS (
               SELECT e.id, e.slug::text AS slug, e.name, e.merged_into, e.moderation_status::text AS m, 0 AS n
                 FROM wishlists w JOIN relief_events e ON e.id = w.event_id WHERE w.id = $1
               UNION ALL
               SELECT e.id, e.slug::text, e.name, e.merged_into, e.moderation_status::text, c.n + 1
                 FROM c JOIN relief_events e ON e.id = c.merged_into WHERE c.n < 10)
             SELECT jsonb_build_object('slug', slug, 'name', name) FROM c WHERE merged_into IS NULL AND m = 'ok'")
            .bind(id).fetch_optional(pool).await?;
        let mut v = v;
        let key = v["org"]["logo_key"].take();
        v["org"]["logo_url"] = crate::orgs::logo_url(key.as_str());
        v["org"].as_object_mut().map(|o| o.remove("logo_key"));
        v["event"] = event.unwrap_or(Value::Null);
        if let (Some(b), Some(x)) = (body.as_object_mut(), v.as_object()) {
            b.extend(x.clone());
        }
        Ok(())
    }

    #[derive(serde::Deserialize)]
    pub struct PageQ {
        page: Option<i64>,
    }

    pub async fn events(
        State(st): State<AppState>,
        Query(q): Query<PageQ>,
    ) -> Result<Response, AppError> {
        let page = q.page.unwrap_or(1).clamp(1, 100);
        let mut rows: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {j} FROM relief_events WHERE merged_into IS NULL AND moderation_status = 'ok'
               AND EXISTS (SELECT 1 FROM wishlists w WHERE w.event_id = relief_events.id AND {LIVE_SITE})
             ORDER BY occurred_on DESC NULLS LAST, id LIMIT $1 OFFSET $2", j = crate::relief_events::J)))
            .bind(EVENTS_PAGE + 1).bind((page - 1) * EVENTS_PAGE).fetch_all(&st.pool).await?;
        let more = rows.len() as i64 > EVENTS_PAGE;
        rows.truncate(EVENTS_PAGE as usize);
        Ok((
            CACHE,
            Json(json!({ "events": rows, "next_page": more.then_some(page + 1) })),
        )
            .into_response())
    }

    pub async fn event(
        State(st): State<AppState>,
        Path(slug): Path<String>,
    ) -> Result<Response, AppError> {
        if !crate::validate::slug_ok(&slug) {
            return Err(AppError::NotFound);
        }
        // 沿 merged_into 走到最終事件（最多 10 跳；環或過長視為不存在）
        let mut cur = slug.clone();
        let mut seen = vec![slug.clone()];
        let ev: (Uuid, String, Option<String>, String) = loop {
            let r: (Uuid, String, Option<String>, String) = sqlx::query_as(
                "SELECT e.id, e.slug::text, m.slug::text, e.moderation_status::text FROM relief_events e LEFT JOIN relief_events m ON m.id = e.merged_into WHERE e.slug = $1::bpchar")
                .bind(&cur).fetch_optional(&st.pool).await?.ok_or(AppError::NotFound)?;
            match r.2.clone() {
                Some(next) if seen.len() <= 10 && !seen.contains(&next) => {
                    seen.push(next.clone());
                    cur = next;
                }
                Some(_) => return Err(AppError::NotFound),
                None => break r,
            }
        };
        if ev.3 != "ok" {
            return Err(AppError::NotFound);
        }
        if seen.len() > 1 {
            return Ok((
                CACHE,
                Json(json!({ "merged_into": ev.1, "event": null, "sites": [] })),
            )
                .into_response());
        }
        let event: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM relief_events WHERE id = $1",
            crate::relief_events::J
        )))
        .bind(ev.0)
        .fetch_one(&st.pool)
        .await?;
        // 尚未滿足：數量型 qty_claimed < qty_needed；眾籌型只有 open 算（funded / fulfilled 已達標，expired 已結束不再募）
        let sites: Vec<Value> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT jsonb_build_object('slug', w.slug, 'title', w.title, 'site_address', w.site_address, 'site_status', w.site_status,
                      'location', CASE WHEN w.site_lat IS NOT NULL THEN jsonb_build_object('lat', w.site_lat, 'lng', w.site_lng) END,
                      'org', jsonb_build_object('slug', o.slug, 'display_name', o.display_name),
                      'needs', jsonb_build_object({needs}))
               FROM wishlists w JOIN organizations o ON o.id = w.org_id
               LEFT JOIN wishlist_items i ON i.wishlist_id = w.id AND i.deleted_at IS NULL
              WHERE w.event_id = $1 AND {LIVE_SITE}
              GROUP BY w.id, o.id ORDER BY w.created_at, w.id",
            needs = ["critical", "high", "medium", "low"].map(|u| format!(
                "'{u}', count(i.id) FILTER (WHERE i.urgency = '{u}' AND i.funding_mode <> 'support' AND CASE WHEN i.funding_mode = 'crowdfund' THEN i.funding_status = 'open' ELSE i.qty_claimed < i.qty_needed END)"
            )).join(","))))
            .bind(ev.0).fetch_all(&st.pool).await?;
        Ok((
            CACHE,
            Json(json!({ "event": event, "sites": sites, "merged_into": null })),
        )
            .into_response())
    }

    pub async fn org(
        State(st): State<AppState>,
        Path(slug): Path<String>,
    ) -> Result<Response, AppError> {
        if !crate::validate::slug_ok(&slug) {
            return Err(AppError::NotFound);
        }
        let (id, mut v): (Uuid, Value) = sqlx::query_as(
            "SELECT id, jsonb_build_object('slug', slug, 'display_name', display_name, 'intro', intro, 'website', website,
                    'public_email', public_email, 'public_phone', public_phone, 'logo_key', logo_key,
                    -- 與據點頁同一組公開欄位；效期以台北日期比對，快取 s-maxage=10 且不帶 ETag，到期不必 purge
                    'permits', COALESCE((SELECT jsonb_agg(jsonb_build_object('permit_no', p.permit_no, 'valid_from', p.valid_from, 'valid_to', p.valid_to) ORDER BY p.valid_to, p.id)
                                           FROM org_permits p WHERE p.org_id = organizations.id AND p.status = 'approved'
                                            AND (now() AT TIME ZONE 'Asia/Taipei')::date BETWEEN p.valid_from AND p.valid_to), '[]'::jsonb),
                    -- 只回總數（D58）；作廢者排除，隨 s-maxage 自然更新，登記實收不 purge
                    'received_qty', (SELECT COALESCE(SUM(r.qty), 0)::bigint FROM receipts r JOIN wishlists w ON w.id = r.wishlist_id
                                      WHERE w.org_id = organizations.id AND w.type = 'relief' AND w.deleted_at IS NULL AND r.voided_at IS NULL))
               FROM organizations WHERE slug = $1::bpchar AND verification_status = 'verified'")
            .bind(&slug).fetch_optional(&st.pool).await?.ok_or(AppError::NotFound)?;
        let key = v["logo_key"].take();
        v["logo_url"] = crate::orgs::logo_url(key.as_str());
        v.as_object_mut().map(|o| o.remove("logo_key"));
        // sites（救災據點，有事件）與 lists（公益清單，無事件）同一句查詢帶回，不多一次往返
        let both: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT jsonb_build_object(
                'sites', COALESCE((SELECT jsonb_agg(jsonb_build_object('slug', w.slug, 'title', w.title, 'site_address', w.site_address, 'site_status', w.site_status,
                                                    'event', jsonb_build_object('slug', e.slug, 'name', e.name)) ORDER BY w.created_at, w.id)
                                     FROM wishlists w JOIN relief_events e ON e.id = w.event_id WHERE w.org_id = $1 AND {LIVE_SITE}), '[]'::jsonb),
                'lists', COALESCE((SELECT jsonb_agg(jsonb_build_object('slug', w.slug, 'title', w.title, 'site_address', w.site_address, 'site_status', w.site_status)
                                                    ORDER BY w.created_at, w.id)
                                     FROM wishlists w WHERE w.org_id = $1 AND w.event_id IS NULL AND {LIVE_SITE}), '[]'::jsonb))")))
            .bind(id).fetch_one(&st.pool).await?;
        v["sites"] = both["sites"].clone();
        v["lists"] = both["lists"].clone();
        Ok((CACHE, Json(v)).into_response())
    }
}
