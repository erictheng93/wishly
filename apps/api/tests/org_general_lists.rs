//! 公益清單（type='relief'、屬於組織、event_id 與 permit_id 皆 NULL；spec 2026-11-29-org-general-wishlists-design）。
//! 開關關閉的案例在 charity_lists_disabled.rs（config 為全域單例）；schema 在 org_schema.rs，恢復在 org_restore.rs。
mod common;
use axum::http::StatusCode;
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

struct Fx {
    org: Uuid,
    org_slug: String,
    owner: TestUser,
    coord: TestUser,
}
/// verified 組織（沒有任何許可）+ owner + coordinator
async fn fx(pool: &PgPool) -> Fx {
    let owner = user(pool, "建立者小美").await;
    sqlx::query("UPDATE users SET handle='creator' WHERE id=$1")
        .bind(owner.id)
        .execute(pool)
        .await
        .unwrap();
    let org = org(pool, owner.id, "verified").await;
    member(pool, org, owner.id, "owner").await;
    let coord = user(pool, "coord").await;
    member(pool, org, coord.id, "coordinator").await;
    let org_slug = sqlx::query_scalar("SELECT slug::text FROM organizations WHERE id=$1")
        .bind(org)
        .fetch_one(pool)
        .await
        .unwrap();
    Fx {
        org,
        org_slug,
        owner,
        coord,
    }
}
fn general_body() -> Value {
    json!({"title":"育幼院常態物資","site_address":"花蓮縣光復鄉中山路一號",
        "recipient_name":"王小明","recipient_phone":"0912-345-678"})
}
async fn create_general(pool: &PgPool, f: &Fx, tok: &str) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "POST",
        &format!("/orgs/{}/sites", f.org),
        &ck(tok),
        Some(general_body()),
    )
    .await;
    (s, v)
}
fn id(v: &Value) -> Uuid {
    v["id"].as_str().unwrap().parse().unwrap()
}
async fn patch(pool: &PgPool, tok: &str, wl: Uuid, b: Value) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "PATCH",
        &format!("/wishlists/{wl}"),
        &ck(tok),
        Some(b),
    )
    .await;
    (s, v)
}
async fn get(pool: &PgPool, path: &str, h: &Hdr) -> (StatusCode, Value) {
    let (s, _, v) = call(pool, "GET", path, h, None).await;
    (s, v)
}
fn ptr_code(v: &Value) -> (&str, &str) {
    (
        v["errors"][0]["pointer"].as_str().unwrap_or(""),
        v["errors"][0]["code"].as_str().unwrap_or(""),
    )
}
/// 直接建一份已上線的公益清單並加一個數量品項；回 (清單, 品項)
async fn live_list(pool: &PgPool, f: &Fx) -> (TestList, Uuid) {
    let l = general_site(pool, f.org, f.owner.id, "active").await;
    let it = relief_item(pool, l.id, 10).await;
    (l, it)
}

// ---------- 建立 ----------

#[sqlx::test(migrations = "../../db/migrations")]
async fn relief_site_needs_permit_even_if_org_has_none(pool: PgPool) {
    let f = fx(&pool).await;
    let (ev, _) = event(&pool, f.org).await;
    // 有事件、沒帶許可 → 救災據點分支，REQUIRED /permit_id
    let mut b = general_body();
    b["event_id"] = json!(ev);
    let (s, _, v) = call(
        &pool,
        "POST",
        &format!("/orgs/{}/sites", f.org),
        &ck(&f.coord.token),
        Some(b.clone()),
    )
    .await;
    assert_eq!(
        (s, ptr_code(&v)),
        (StatusCode::UNPROCESSABLE_ENTITY, ("/permit_id", "REQUIRED")),
        "{v}"
    );
    // 帶別組織的許可 → INVALID
    let other = org(&pool, f.owner.id, "verified").await;
    b["permit_id"] = json!(permit(&pool, other, "approved", 30).await);
    let (s, _, v) = call(
        &pool,
        "POST",
        &format!("/orgs/{}/sites", f.org),
        &ck(&f.coord.token),
        Some(b),
    )
    .await;
    assert_eq!(
        (s, ptr_code(&v)),
        (StatusCode::UNPROCESSABLE_ENTITY, ("/permit_id", "INVALID")),
        "{v}"
    );
    // 只帶許可、省略事件 → REQUIRED /event_id
    let mut b = general_body();
    b["permit_id"] = json!(permit(&pool, f.org, "approved", 30).await);
    let (s, _, v) = call(
        &pool,
        "POST",
        &format!("/orgs/{}/sites", f.org),
        &ck(&f.coord.token),
        Some(b),
    )
    .await;
    assert_eq!(
        (s, ptr_code(&v)),
        (StatusCode::UNPROCESSABLE_ENTITY, ("/event_id", "REQUIRED")),
        "{v}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM wishlists WHERE type='relief'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn coordinator_creates_general_list_volunteer_cannot(pool: PgPool) {
    let f = fx(&pool).await;
    let vol = user(&pool, "vol").await;
    member(&pool, f.org, vol.id, "volunteer").await;
    let (s, v) = create_general(&pool, &f, &vol.token).await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("ORG_ROLE_REQUIRED"))
    );
    let (s, v) = create_general(&pool, &f, &f.coord.token).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(
        (
            v["type"].as_str(),
            v["visibility"].as_str(),
            v["status"].as_str(),
            v["site_status"].as_str()
        ),
        (
            Some("relief"),
            Some("public"),
            Some("draft"),
            Some("active")
        )
    );
    assert!(v["event_id"].is_null() && v["permit_id"].is_null(), "{v}");
    assert_eq!(v["org_id"], json!(f.org));
    // 收件地址寫入（眾籌採購用）
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM shipping_addresses WHERE wishlist_id=$1")
        .bind(id(&v))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // 稽核：event / permit 皆 null
    let diff: Value = sqlx::query_scalar(
        "SELECT diff FROM audit_logs WHERE action='site.create' AND entity_id=$1",
    )
    .bind(id(&v))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(diff["event_id"], Value::Null, "{diff}");
    assert_eq!(diff["permit_id"], Value::Null, "{diff}");
    assert_eq!(diff["org_id"], json!(f.org));
}

/// 公益清單分支沒有許可查詢可間接擋住未認證組織，要直接驗 verified
#[sqlx::test(migrations = "../../db/migrations")]
async fn unverified_org_cannot_create_general_list(pool: PgPool) {
    let mut f = fx(&pool).await;
    for status in ["draft", "pending", "rejected"] {
        f.org = org(&pool, f.owner.id, status).await;
        member(&pool, f.org, f.coord.id, "coordinator").await;
        let (s, v) = create_general(&pool, &f, &f.coord.token).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::FORBIDDEN, Some("ORG_NOT_VERIFIED")),
            "{status} {v}"
        );
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM wishlists WHERE type='relief'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    f.org = org(&pool, f.owner.id, "verified").await;
    member(&pool, f.org, f.coord.id, "coordinator").await;
    assert_eq!(
        create_general(&pool, &f, &f.coord.token).await.0,
        StatusCode::CREATED
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn create_event_requires_an_approved_permit(pool: PgPool) {
    let f = fx(&pool).await;
    let body = json!({"name":"花蓮地震","hazard_type":"earthquake","counties":["花蓮縣"],"occurred_on":"2026-04-03"});
    let uri = format!("/orgs/{}/events", f.org);
    let (s, _, v) = call(&pool, "POST", &uri, &ck(&f.coord.token), Some(body.clone())).await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("PERMIT_REQUIRED")),
        "{v}"
    );
    // 只有未核准的許可也不行
    permit(&pool, f.org, "pending", 30).await;
    let (s, _, v) = call(&pool, "POST", &uri, &ck(&f.coord.token), Some(body.clone())).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    permit(&pool, f.org, "approved", 30).await;
    let (s, _, v) = call(&pool, "POST", &uri, &ck(&f.coord.token), Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

// ---------- PATCH ----------

/// 建立事件須有「目前有效」的許可：只剩過期的 approved 許可一樣 409，有效的才 201
#[sqlx::test(migrations = "../../db/migrations")]
async fn create_event_requires_a_currently_valid_permit(pool: PgPool) {
    let f = fx(&pool).await;
    let body = json!({"name":"花蓮地震","hazard_type":"earthquake","counties":["花蓮縣"],"occurred_on":"2026-04-03"});
    let uri = format!("/orgs/{}/events", f.org);
    permit(&pool, f.org, "approved", -10).await; // 已過期
    let (s, _, v) = call(&pool, "POST", &uri, &ck(&f.coord.token), Some(body.clone())).await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("PERMIT_REQUIRED")),
        "{v}"
    );
    permit(&pool, f.org, "approved", 30).await;
    let (s, _, v) = call(&pool, "POST", &uri, &ck(&f.coord.token), Some(body)).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_publish_pause_resume_close(pool: PgPool) {
    let f = fx(&pool).await;
    let (_, v) = create_general(&pool, &f, &f.coord.token).await;
    let wl = id(&v);
    relief_item(&pool, wl, 5).await;
    for (b, status, site) in [
        (json!({"status":"active"}), "active", "active"),
        (json!({"site_status":"paused"}), "active", "paused"),
        (json!({"site_status":"active"}), "active", "active"),
        (json!({"site_status":"closed"}), "active", "closed"),
        (json!({"site_status":"active"}), "active", "active"),
        (json!({"status":"closed"}), "closed", "active"),
        (json!({"status":"active"}), "active", "active"),
    ] {
        let (s, v) = patch(&pool, &f.coord.token, wl, b.clone()).await;
        assert_eq!(s, StatusCode::OK, "{b} {v}");
        assert_eq!(
            (v["status"].as_str(), v["site_status"].as_str()),
            (Some(status), Some(site)),
            "{b}"
        );
    }
    // 既有地址欄位照常可改
    let (s, v) = patch(
        &pool,
        &f.coord.token,
        wl,
        json!({"site_address":"花蓮縣光復鄉中山路二號"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_rejects_event_and_permit_changes(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let (ev, _) = event(&pool, f.org).await;
    let p = permit(&pool, f.org, "approved", 30).await;
    for (k, val) in [("event_id", ev), ("permit_id", p)] {
        let (s, v) = patch(&pool, &f.coord.token, l.id, json!({ k: val })).await;
        assert_eq!(
            (s, ptr_code(&v)),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                (format!("/{k}").as_str(), "NOT_APPLICABLE")
            ),
            "{v}"
        );
    }
    let (e, p2): (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT event_id, permit_id FROM wishlists WHERE id=$1")
            .bind(l.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((e, p2), (None, None));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_fixed_fields_are_422_not_500(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let tomorrow = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string();
    for (b, want) in [
        (
            json!({"visibility":"private"}),
            ("/visibility", "IMMUTABLE"),
        ),
        (
            json!({"show_claimer_names":true}),
            ("/show_claimer_names", "NOT_APPLICABLE"),
        ),
        (
            json!({"surprise_mode":true,"event_date":tomorrow}),
            ("/surprise_mode", "NOT_APPLICABLE"),
        ),
    ] {
        let (s, v) = patch(&pool, &f.coord.token, l.id, b.clone()).await;
        assert_eq!(
            (s, ptr_code(&v)),
            (StatusCode::UNPROCESSABLE_ENTITY, want),
            "{b} {v}"
        );
    }
}

/// §10：救災據點帶 surprise_mode=true 與未來的 event_date 原本回 500（撞 wishlists_surprise_not_relief）
#[sqlx::test(migrations = "../../db/migrations")]
async fn relief_site_surprise_mode_is_422_not_500(pool: PgPool) {
    let f = fx(&pool).await;
    let p = permit(&pool, f.org, "approved", 30).await;
    let (ev, _) = event(&pool, f.org).await;
    let s = site(&pool, f.org, f.owner.id, ev, p, "active").await;
    let tomorrow = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string();
    let (st, v) = patch(
        &pool,
        &f.coord.token,
        s.id,
        json!({"surprise_mode":true,"event_date":tomorrow}),
    )
    .await;
    assert_eq!(
        (st, ptr_code(&v)),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            ("/surprise_mode", "NOT_APPLICABLE")
        ),
        "{v}"
    );
    // 關閉驚喜模式（false）照舊放行
    let (st, v) = patch(&pool, &f.coord.token, s.id, json!({"surprise_mode":false})).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_rejects_personal_shipping_address(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let (s, _, _) = call(
        &pool,
        "PUT",
        &format!("/wishlists/{}/shipping-address", l.id),
        &ck(&f.coord.token),
        Some(
            json!({"recipient_name":"某人","phone":"0912345678","address":"台北市中正區某路一號"}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _, _) = call(
        &pool,
        "POST",
        &format!("/wishlists/{}/shipping-address/from-default", l.id),
        &ck(&f.coord.token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM shipping_addresses WHERE wishlist_id=$1")
        .bind(l.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// 並行撤銷 vs 公益清單上線：上線等組織列鎖，之後看見撤銷（比照 publish_waits_on_org_lock_then_sees_revocation）
#[sqlx::test(migrations = "../../db/migrations")]
async fn general_publish_waits_on_org_lock_then_sees_revocation(pool: PgPool) {
    let f = fx(&pool).await;
    let (_, v) = create_general(&pool, &f, &f.coord.token).await;
    let wid = id(&v);
    relief_item(&pool, wid, 5).await;
    let app = test_app(&pool);
    let mut tx = pool.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT id FROM organizations WHERE id=$1 FOR UPDATE")
        .bind(f.org)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(f.org)
    .execute(&mut *tx)
    .await
    .unwrap();
    let (a2, uri, tok) = (
        app.clone(),
        format!("/wishlists/{wid}"),
        f.coord.token.clone(),
    );
    let h = tokio::spawn(async move {
        call_app(
            &a2,
            "PATCH",
            &uri,
            &ck(&tok),
            Some(json!({"status":"active"})),
        )
        .await
    });
    wait_for_blocked(&pool, pid, 1).await;
    tx.commit().await.unwrap();
    let (s, _, e) = h.await.unwrap();
    assert_eq!(
        (s, e["code"].as_str().unwrap_or("")),
        (StatusCode::FORBIDDEN, "ORG_NOT_VERIFIED"),
        "general list publish ignored the concurrent revocation: {e}"
    );
    let st: String = sqlx::query_scalar("SELECT status::text FROM wishlists WHERE id=$1")
        .bind(wid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(st, "draft");
}

// ---------- 撤銷 ----------

#[sqlx::test(migrations = "../../db/migrations")]
async fn revoke_demotes_general_list_and_stops_claims(pool: PgPool) {
    let cdn = common::cdn::init();
    let f = fx(&pool).await;
    let st = staff(&pool, "staff").await;
    let (l, it) = live_list(&pool, &f).await;
    let (tok, _) = user_claim(&pool, it, 1).await; // 撤銷前可認捐
    let (s, _, b) = call(
        &pool,
        "POST",
        &format!("/admin/orgs/{}/review", f.org),
        &ck(&st.token),
        Some(json!({"decision":"reject","note":"組織資格已失效"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (status, marked): (String, bool) = sqlx::query_as(
        "SELECT status::text, revoke_paused_at IS NOT NULL FROM wishlists WHERE id=$1",
    )
    .bind(l.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((status.as_str(), marked), ("draft", true));
    cdn.wait_for(&l.slug).await;
    // 撤銷後新認捐不是 201
    let other = user(&pool, "後來的人").await;
    let (s, _, v) = call(
        &pool,
        "POST",
        &format!("/items/{it}/claims"),
        &[ck(&other.token), idem(Uuid::new_v4())].concat(),
        Some(json!({"qty":1})),
    )
    .await;
    assert!(
        s == StatusCode::NOT_FOUND || s == StatusCode::CONFLICT,
        "{s} {v}"
    );
    // 撤銷時有進行中認捐的捐助者收到 site.paused，payload 標為公益清單
    let general: Vec<Value> = sqlx::query_scalar(
        "SELECT payload->'general' FROM notifications WHERE kind='site.paused' AND payload->>'wishlist_id'=$1",
    )
    .bind(l.id.to_string())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(general, vec![json!(true)]);
    let _ = tok;
}

// ---------- 公開面 ----------

#[sqlx::test(migrations = "../../db/migrations")]
async fn share_page_shows_org_not_creator(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let (s, v) = get(&pool, &format!("/public/wishlists/{}", l.slug), &vec![]).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["owner"].is_null(), "{v}");
    assert!(!v["org"].is_null(), "{v}");
    assert!(v["event"].is_null() && v["permit"].is_null(), "{v}");
    let raw = v.to_string();
    assert!(
        !raw.contains("建立者小美") && !raw.contains("creator"),
        "{raw}"
    );
    // 建立者停權也照常顯示（#253）
    sqlx::query("UPDATE users SET blocked_at=now() WHERE id=$1")
        .bind(f.owner.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        get(&pool, &format!("/public/wishlists/{}", l.slug), &vec![])
            .await
            .0,
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn org_page_lists_general_lists_separately_from_sites(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let p = permit(&pool, f.org, "approved", 30).await;
    let (ev, _) = event(&pool, f.org).await;
    let s = site(&pool, f.org, f.owner.id, ev, p, "active").await;
    // 草稿、暫停的公益清單不列
    general_site(&pool, f.org, f.owner.id, "draft").await;
    let paused = general_site(&pool, f.org, f.owner.id, "active").await;
    sqlx::query("UPDATE wishlists SET site_status='paused' WHERE id=$1")
        .bind(paused.id)
        .execute(&pool)
        .await
        .unwrap();
    let (st, v) = get(&pool, &format!("/public/orgs/{}", f.org_slug), &vec![]).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let lists = v["lists"].as_array().unwrap();
    assert_eq!(lists.len(), 1, "{v}");
    assert_eq!(
        lists[0]["slug"].as_str().map(str::trim),
        Some(l.slug.trim())
    );
    assert_eq!(lists[0]["site_status"], "active");
    let sites = v["sites"].as_array().unwrap();
    assert_eq!(sites.len(), 1, "{v}");
    assert_eq!(
        sites[0]["slug"].as_str().map(str::trim),
        Some(s.slug.trim())
    );
    assert!(sites[0]["event"]["slug"].is_string());
    // 公開回應不含建立者個人身分
    let raw = v.to_string();
    assert!(
        !raw.contains("建立者小美") && !raw.contains("creator"),
        "{raw}"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_not_on_event_pages(pool: PgPool) {
    let f = fx(&pool).await;
    let (g, _) = live_list(&pool, &f).await;
    // 事件頁只含有事件的據點，公益清單不算；事件列表只列有上線據點的事件
    let p = permit(&pool, f.org, "approved", 30).await;
    let (ev, evs) = event(&pool, f.org).await;
    let s = site(&pool, f.org, f.owner.id, ev, p, "active").await;
    let (_, v) = get(&pool, "/public/relief-events", &vec![]).await;
    assert_eq!(v["events"].as_array().unwrap().len(), 1, "{v}");
    let (st, v) = get(&pool, &format!("/public/relief-events/{evs}"), &vec![]).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let slugs: Vec<&str> = v["sites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["slug"].as_str().unwrap().trim())
        .collect();
    assert_eq!(slugs, vec![s.slug.trim()], "{v}");
    assert!(!v.to_string().contains(g.slug.trim()), "{v}");
    // 只有公益清單、沒有據點的組織：事件列表為空
    sqlx::query("UPDATE wishlists SET status='draft' WHERE id=$1")
        .bind(s.id)
        .execute(&pool)
        .await
        .unwrap();
    let (_, v) = get(&pool, "/public/relief-events", &vec![]).await;
    assert_eq!(v["events"].as_array().unwrap().len(), 0, "{v}");
}

/// 探索頁的 slug 清單（去空白）
async fn explore_slugs(pool: &PgPool, q: &str) -> Vec<String> {
    let (s, v) = get(pool, &format!("/public/wishlists{q}"), &vec![]).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v["wishlists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["slug"].as_str().unwrap().trim().to_string())
        .collect()
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn explore_lists_general_list_without_creator(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let (s, v) = get(&pool, "/public/wishlists", &vec![]).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let w = &v["wishlists"][0];
    assert_eq!(
        w["slug"].as_str().map(str::trim),
        Some(l.slug.trim()),
        "{v}"
    );
    assert_eq!(w["type"], "relief");
    assert!(w["owner"].is_null(), "{v}");
    assert_eq!(w["org"]["name"], "測試協會");
    assert_eq!(w["org"]["slug"].as_str(), Some(f.org_slug.trim()));
    let raw = v.to_string();
    assert!(
        !raw.contains("建立者小美") && !raw.contains("creator"),
        "{raw}"
    );
    // 個人清單照舊：有 owner、org 為 null
    let u = user(&pool, "個人").await;
    let mine = wishlist(&pool, u.id, ListOpts::default()).await;
    item(&pool, mine.id, "禮物", 1).await;
    let (_, v) = get(&pool, "/public/wishlists", &vec![]).await;
    let p = v["wishlists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["slug"].as_str().map(str::trim) == Some(mine.slug.trim()))
        .unwrap();
    assert_eq!(p["owner"]["display_name"], "個人");
    assert!(p["org"].is_null(), "{p}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn explore_hides_non_live_general_lists(pool: PgPool) {
    let f = fx(&pool).await;
    // 救災據點（有事件）不列
    let p = permit(&pool, f.org, "approved", 30).await;
    let (ev, _) = event(&pool, f.org).await;
    let s = site(&pool, f.org, f.owner.id, ev, p, "active").await;
    relief_item(&pool, s.id, 5).await;
    assert!(explore_slugs(&pool, "").await.is_empty());
    // 上線的公益清單 → 列；逐一破壞條件 → 不列
    let (l, _) = live_list(&pool, &f).await;
    let slugs = explore_slugs(&pool, "").await;
    assert_eq!(slugs, vec![l.slug.trim().to_string()]);
    for (bad, ok) in [
        ("status='draft'", "status='active'"),
        ("site_status='paused'", "site_status='active'"),
        (
            "moderation_status='hidden', moderation_reason='x'",
            "moderation_status='ok', moderation_reason=NULL",
        ),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE wishlists SET {bad} WHERE id=$1"
        )))
        .bind(l.id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(explore_slugs(&pool, "").await.is_empty(), "{bad}");
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE wishlists SET {ok} WHERE id=$1"
        )))
        .bind(l.id)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(f.org)
    .execute(&pool)
    .await
    .unwrap();
    assert!(explore_slugs(&pool, "").await.is_empty(), "org rejected");
    sqlx::query(
        "UPDATE organizations SET verification_status='verified', verified_at=now() WHERE id=$1",
    )
    .bind(f.org)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE wishlist_items SET deleted_at=now() WHERE wishlist_id=$1")
        .bind(l.id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(explore_slugs(&pool, "").await.is_empty(), "no items");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn explore_general_list_survives_creator_block_but_personal_does_not(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let u = user(&pool, "個人").await;
    let mine = wishlist(&pool, u.id, ListOpts::default()).await;
    item(&pool, mine.id, "禮物", 1).await;
    sqlx::query("UPDATE users SET blocked_at=now() WHERE id = ANY($1)")
        .bind(vec![f.owner.id, u.id])
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        explore_slugs(&pool, "").await,
        vec![l.slug.trim().to_string()]
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn explore_type_filter_relief_only_general(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let u = user(&pool, "個人").await;
    let mine = wishlist(&pool, u.id, ListOpts::default()).await;
    item(&pool, mine.id, "禮物", 1).await;
    assert_eq!(
        explore_slugs(&pool, "?type=relief").await,
        vec![l.slug.trim().to_string()]
    );
    assert_eq!(
        explore_slugs(&pool, "?type=registry").await,
        vec![mine.slug.trim().to_string()]
    );
}

async fn support_item_for(pool: &PgPool, tok: &str, wl: Uuid, slug: &str) -> StatusCode {
    call(
        pool,
        "POST",
        &format!("/wishlists/{wl}/items"),
        &ck(tok),
        Some(json!({ "title": "支持", "funding_mode": "support", "support_slug": slug })),
    )
    .await
    .0
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn support_target_requires_live_general_list(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let a = user(&pool, "a").await;
    let mine = wishlist(&pool, a.id, ListOpts::default()).await;
    assert_eq!(
        support_item_for(&pool, &a.token, mine.id, &l.slug).await,
        StatusCode::CREATED
    );
    // 暫停中不可當目標
    sqlx::query("UPDATE wishlists SET site_status='paused' WHERE id=$1")
        .bind(l.id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        support_item_for(&pool, &a.token, mine.id, &l.slug).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    // 組織被撤銷後也不可
    sqlx::query("UPDATE wishlists SET site_status='active' WHERE id=$1")
        .bind(l.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(f.org)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        support_item_for(&pool, &a.token, mine.id, &l.slug).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn donor_profile_and_friend_feed_show_org_not_creator(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, it) = live_list(&pool, &f).await;
    let (tok, cid) = user_claim(&pool, it, 1).await;
    sqlx::query(
        "UPDATE claims SET visibility='public', status='delivered', delivered_at=now() WHERE id=$1",
    )
    .bind(cid)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE users SET handle='donor' WHERE id=(SELECT user_id FROM claims WHERE id=$1)",
    )
    .bind(cid)
    .execute(&pool)
    .await
    .unwrap();
    let (st, v) = get(&pool, "/users/donor", &vec![]).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let w = &v["donations"][0]["wishlist"];
    assert_eq!(
        w["slug"].as_str().map(str::trim),
        Some(l.slug.trim()),
        "{v}"
    );
    assert!(w["owner"].is_null() && !w["org"].is_null(), "{v}");
    let (st, feed) = get(&pool, "/friends/feed", &ck(&tok)).await;
    assert_eq!(st, StatusCode::OK, "{feed}");
    let e = feed["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "delivered")
        .unwrap_or_else(|| panic!("{feed}"));
    assert_eq!(e["org_slug"], json!(f.org_slug));
    assert!(e["owner"]["id"].is_null() && e["owner"]["handle"].is_null());
    for raw in [v.to_string(), feed.to_string()] {
        assert!(
            !raw.contains("建立者小美") && !raw.contains("creator"),
            "{raw}"
        );
    }
}

// ---------- 其他 ----------

#[sqlx::test(migrations = "../../db/migrations")]
async fn manual_pause_of_general_list_has_no_paused_reason(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    let (s, v) = patch(&pool, &f.coord.token, l.id, json!({"site_status":"paused"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, list) = get(
        &pool,
        &format!("/orgs/{}/sites", f.org),
        &ck(&f.coord.token),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{list}");
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(l.id))
        .unwrap();
    assert_eq!(row["site_status"], "paused");
    assert!(row["paused_reason"].is_null(), "{row}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn permit_expiry_tick_ignores_general_lists(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    // 組織另有一張過期許可與據點：只有據點被暫停
    let p = permit(&pool, f.org, "approved", 30).await;
    let (ev, _) = event(&pool, f.org).await;
    let s = site(&pool, f.org, f.owner.id, ev, p, "active").await;
    sqlx::query("UPDATE org_permits SET valid_from=valid_from-10, valid_to=(now() AT TIME ZONE 'Asia/Taipei')::date-1 WHERE id=$1")
        .bind(p).execute(&pool).await.unwrap();
    assert_eq!(
        wishly_api::relief_events::permit_expiry_tick(&pool)
            .await
            .unwrap(),
        1
    );
    let ss = |id: Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT site_status FROM wishlists WHERE id=$1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(ss(s.id).await, "paused");
    assert_eq!(ss(l.id).await, "active");
    // 公開組織頁仍列出公益清單
    let (_, v) = get(&pool, &format!("/public/orgs/{}", f.org_slug), &vec![]).await;
    assert_eq!(v["lists"].as_array().unwrap().len(), 1, "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn pausing_general_list_notifies_donors_with_general_flag(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, it) = live_list(&pool, &f).await;
    let (_, _) = user_claim(&pool, it, 1).await;
    let (s, v) = patch(&pool, &f.coord.token, l.id, json!({"site_status":"paused"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let p: Value = sqlx::query_scalar("SELECT payload FROM notifications WHERE kind='site.paused'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(p["general"], json!(true), "{p}");
    // 救災據點的同類通知 general=false
    let pm = permit(&pool, f.org, "approved", 30).await;
    let (ev, _) = event(&pool, f.org).await;
    let s2 = site(&pool, f.org, f.owner.id, ev, pm, "active").await;
    let it2 = relief_item(&pool, s2.id, 10).await;
    user_claim(&pool, it2, 1).await;
    patch(
        &pool,
        &f.coord.token,
        s2.id,
        json!({"site_status":"paused"}),
    )
    .await;
    let gens: Vec<bool> = sqlx::query_scalar(
        "SELECT (payload->>'general')::bool FROM notifications WHERE kind='site.paused' ORDER BY payload->>'wishlist_id' = $1 DESC",
    )
    .bind(l.id.to_string())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(gens, vec![true, false]);
}

async fn delete_me(pool: &PgPool, tok: &str) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "DELETE",
        "/me",
        &ck(tok),
        Some(json!({"confirm":"DELETE"})),
    )
    .await;
    (s, v)
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn deleting_creator_hands_general_list_over_or_closes_it(pool: PgPool) {
    let _cdn = common::cdn::init();
    let f = fx(&pool).await;
    let (l, _) = live_list(&pool, &f).await;
    // 另一位 coordinator 可接 → 移交給 owner 角色、仍上線
    let creator = user(&pool, "原建立者").await;
    member(&pool, f.org, creator.id, "coordinator").await;
    sqlx::query("UPDATE wishlists SET owner_id=$2 WHERE id=$1")
        .bind(l.id)
        .bind(creator.id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = delete_me(&pool, &creator.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (owner, st, ss): (Uuid, String, String) =
        sqlx::query_as("SELECT owner_id, status::text, site_status FROM wishlists WHERE id=$1")
            .bind(l.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(owner, f.owner.id);
    assert_eq!((st.as_str(), ss.as_str()), ("active", "active"));
    // 沒有人可接 → site_status=closed（CHECK 仍合法）
    sqlx::query("UPDATE org_members SET disabled_at=now() WHERE org_id=$1 AND user_id=$2")
        .bind(f.org)
        .bind(f.coord.id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = delete_me(&pool, &f.owner.token).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let ss: String = sqlx::query_scalar("SELECT site_status FROM wishlists WHERE id=$1")
        .bind(l.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ss, "closed");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_item_receipt_with_claim_id(pool: PgPool) {
    let f = fx(&pool).await;
    let (l, it) = live_list(&pool, &f).await;
    let (token, claim) = user_claim(&pool, it, 2).await;
    let path = format!("/orgs/{}/receipts", f.org);
    let h = [ck(&f.coord.token), idem(Uuid::new_v4())].concat();
    let (s, _, r) = call(
        &pool,
        "POST",
        &path,
        &h,
        Some(json!({"item_id": it, "qty": 2, "claim_id": claim})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{r}");
    // 登記頁與列表可用
    let (s, v) = get(
        &pool,
        &format!("/orgs/{}/sites/{}/receipts", f.org, l.id),
        &ck(&f.coord.token),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["items"][0]["total"], 2);
    let (_, _, me) = call(&pool, "GET", "/guest/me", &ck(&token), None).await;
    assert_eq!(me["claims"][0]["receipt_received"], true, "{me}");
    // 公開組織頁的實收總數也計入
    let (_, o) = get(&pool, &format!("/public/orgs/{}", f.org_slug), &vec![]).await;
    assert_eq!(o["received_qty"], 2, "{o}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_crowdfund_orders_to_site_address(pool: PgPool) {
    let f = fx(&pool).await;
    let (_, v) = create_general(&pool, &f, &f.coord.token).await;
    let wl = id(&v);
    let item: Uuid = sqlx::query_scalar(
        "INSERT INTO wishlist_items(wishlist_id,title,qty_needed,funding_mode,target_points,funding_status,funding_deadline,fulfillment_type,category,urgency)
         VALUES($1,'發電機',1,'crowdfund',100,'open',now()+interval '7 days','concierge','other','high') RETURNING id")
        .bind(wl).fetch_one(&pool).await.unwrap();
    // 含眾籌品項的公益清單可上線（建立時已寫入收件地址）
    let (s, v) = patch(&pool, &f.coord.token, wl, json!({"status":"active"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let u = user(&pool, "贊").await;
    grant(&pool, u.id, 100).await;
    let app = test_app(&pool);
    let (s, _, v) = pledge(&app, item, &u.token, 100).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let snap: Vec<u8> = sqlx::query_scalar(
        "SELECT shipping_address_snapshot FROM purchase_orders WHERE item_id=$1",
    )
    .bind(item)
    .fetch_one(&pool)
    .await
    .unwrap();
    let j: Value = serde_json::from_str(&wishly_api::sealed::open_str(&snap).unwrap()).unwrap();
    let site_address: String = sqlx::query_scalar("SELECT site_address FROM wishlists WHERE id=$1")
        .bind(wl)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(j["address"], json!(site_address));
    assert_all_reconciled(&pool).await;
}

async fn dec_address(pool: &PgPool, wl: Uuid) -> (String, String, String) {
    let (n, p, a): (Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT recipient_name_enc, phone_enc, address_enc FROM shipping_addresses WHERE wishlist_id=$1",
    )
    .bind(wl)
    .fetch_one(pool)
    .await
    .unwrap();
    let o = |b: &[u8]| wishly_api::sealed::open_str(b).unwrap();
    (o(&n), o(&p), o(&a))
}

/// 建立後可改收件人姓名 / 電話；只帶電話時姓名與地址不變；新採購單快照帶新值；稽核不含明文
#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_recipient_editable_via_patch(pool: PgPool) {
    let f = fx(&pool).await;
    let (_, v) = create_general(&pool, &f, &f.coord.token).await;
    let wl = id(&v);
    let (s, v) = patch(
        &pool,
        &f.coord.token,
        wl,
        json!({"recipient_phone":"02-2345-6789"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!v.to_string().contains("2345"), "回應不可含明文電話：{v}");
    assert_eq!(
        dec_address(&pool, wl).await,
        (
            "王小明".into(),
            "02-2345-6789".into(),
            "花蓮縣光復鄉中山路一號".into()
        )
    );
    let (s, v) = patch(
        &pool,
        &f.coord.token,
        wl,
        json!({"recipient_name":"李大華","recipient_phone":"0922-111-222"}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let item: Uuid = sqlx::query_scalar(
        "INSERT INTO wishlist_items(wishlist_id,title,qty_needed,funding_mode,target_points,funding_status,funding_deadline,fulfillment_type,category,urgency)
         VALUES($1,'發電機',1,'crowdfund',100,'open',now()+interval '7 days','concierge','other','high') RETURNING id")
        .bind(wl).fetch_one(&pool).await.unwrap();
    let (s, v) = patch(&pool, &f.coord.token, wl, json!({"status":"active"})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let u = user(&pool, "贊").await;
    grant(&pool, u.id, 100).await;
    let app = test_app(&pool);
    let (s, _, v) = pledge(&app, item, &u.token, 100).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let snap: Vec<u8> = sqlx::query_scalar(
        "SELECT shipping_address_snapshot FROM purchase_orders WHERE item_id=$1",
    )
    .bind(item)
    .fetch_one(&pool)
    .await
    .unwrap();
    let j: Value = serde_json::from_str(&wishly_api::sealed::open_str(&snap).unwrap()).unwrap();
    assert_eq!(
        (j["recipient_name"].as_str(), j["phone"].as_str()),
        (Some("李大華"), Some("0922-111-222"))
    );
    assert_eq!(j["address"], json!("花蓮縣光復鄉中山路一號"));
    let diffs: Vec<Value> = sqlx::query_scalar(
        "SELECT diff FROM audit_logs WHERE action='wishlist.shipping_address.update' AND entity_id=$1",
    )
    .bind(wl)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(diffs.len(), 2);
    for d in diffs {
        assert_eq!(d, json!({"changed": true}));
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn recipient_patch_validation_and_permissions(pool: PgPool) {
    let f = fx(&pool).await;
    let (_, v) = create_general(&pool, &f, &f.coord.token).await;
    let wl = id(&v);
    let (s, v) = patch(
        &pool,
        &f.coord.token,
        wl,
        json!({"recipient_phone":"abcdefgh"}),
    )
    .await;
    assert_eq!(
        (s, ptr_code(&v)),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            ("/recipient_phone", "FORMAT")
        )
    );
    let (s, _) = patch(&pool, &f.coord.token, wl, json!({"recipient_name":""})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = patch(&pool, &f.coord.token, wl, json!({"recipient_phone":null})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // 個人清單
    let me = user(&pool, "個人").await;
    let own = wishlist(
        &pool,
        me.id,
        ListOpts {
            status: Some("draft"),
            ..Default::default()
        },
    )
    .await;
    for k in ["recipient_name", "recipient_phone"] {
        let (s, v) = patch(&pool, &me.token, own.id, json!({ k: "王小明" })).await;
        assert_eq!(
            (s, ptr_code(&v)),
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                (format!("/{k}").as_str(), "NOT_APPLICABLE")
            )
        );
    }
    // volunteer（非 owner / coordinator）與既有 PATCH 無權限時相同
    let vw = user(&pool, "vw").await;
    member(&pool, f.org, vw.id, "volunteer").await;
    let base = patch(&pool, &vw.token, wl, json!({"title":"改標題"})).await;
    let got = patch(
        &pool,
        &vw.token,
        wl,
        json!({"recipient_phone":"0911-000-000"}),
    )
    .await;
    assert_eq!(base, got);
    assert_ne!(base.0, StatusCode::OK);
    assert_eq!(dec_address(&pool, wl).await.1, "0912-345-678");
}

/// 公開 status 帶出開關（dev 預設開）
#[sqlx::test(migrations = "../../db/migrations")]
async fn public_status_reports_charity_flag(pool: PgPool) {
    let (s, v) = get(&pool, "/public/status", &vec![]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["charity_lists_enabled"], true, "{v}");
}

/// 座標只給救災據點（#200）：公益清單建立 / 修改、個人清單修改皆 NOT_APPLICABLE
#[sqlx::test(migrations = "../../db/migrations")]
async fn location_not_applicable_outside_relief_sites(pool: PgPool) {
    let f = fx(&pool).await;
    let loc = json!({"lat":23.669,"lng":121.423});
    let want = ("/location", "NOT_APPLICABLE");
    let mut b = general_body();
    b["location"] = loc.clone();
    let (s, _, v) = call(
        &pool,
        "POST",
        &format!("/orgs/{}/sites", f.org),
        &ck(&f.coord.token),
        Some(b),
    )
    .await;
    assert_eq!(
        (s, ptr_code(&v)),
        (StatusCode::UNPROCESSABLE_ENTITY, want),
        "{v}"
    );
    let (l, _) = live_list(&pool, &f).await;
    let me = user(&pool, "p").await;
    let mine = wishlist(&pool, me.id, ListOpts::default()).await;
    for (tok, wl) in [(&f.coord.token, l.id), (&me.token, mine.id)] {
        for val in [loc.clone(), Value::Null] {
            let (s, v) = patch(&pool, tok, wl, json!({ "location": val })).await;
            assert_eq!(
                (s, ptr_code(&v)),
                (StatusCode::UNPROCESSABLE_ENTITY, want),
                "{v}"
            );
        }
    }
}
