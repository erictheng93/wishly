//! 災害事件：建立、查重、編輯、合併（含併發）與下架。
mod common;
use axum::http::StatusCode;
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

fn body(county: &str, date: &str) -> Value {
    json!({"name":"0403 地震","hazard_type":"earthquake","counties":[county],"occurred_on":date})
}
async fn post_ev(pool: &PgPool, tok: &str, org: Uuid, b: Value) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "POST",
        &format!("/orgs/{org}/events"),
        &ck(tok),
        Some(b),
    )
    .await;
    (s, v)
}
async fn merge(pool: &PgPool, tok: &str, from: Uuid, into: Uuid) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "POST",
        &format!("/admin/relief-events/{from}/merge"),
        &ck(tok),
        Some(json!({"into": into})),
    )
    .await;
    (s, v)
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn unverified_org_cannot_create_event(pool: PgPool) {
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "pending").await;
    member(&pool, o, u.id, "owner").await;
    let (s, v) = post_ev(&pool, &u.token, o, body("花蓮縣", "2026-10-20")).await;
    assert_eq!(
        (s, v["code"].as_str().unwrap()),
        (StatusCode::FORBIDDEN, "ORG_NOT_VERIFIED")
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn create_then_similar_within_7_days_same_county(pool: PgPool) {
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    member(&pool, o, u.id, "coordinator").await;
    // 建立事件需至少一張已核准許可
    permit(&pool, o, "approved", 30).await;
    let (s, v) = post_ev(&pool, &u.token, o, body("花蓮縣", "2026-10-20")).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(v["merged_into"], Value::Null);
    let q = |c: &'static str, d: &'static str| {
        let pool = pool.clone();
        let t = u.token.clone();
        async move {
            let (_, _, v) = call(
                &pool,
                "GET",
                &format!("/relief-events/similar?county={c}&date={d}"),
                &ck(&t),
                None,
            )
            .await;
            v.as_array().unwrap().len()
        }
    };
    assert_eq!(q("花蓮縣", "2026-10-25").await, 1);
    assert_eq!(q("花蓮縣", "2026-11-05").await, 0);
    assert_eq!(q("臺東縣", "2026-10-25").await, 0);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invalid_county_422(pool: PgPool) {
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    member(&pool, o, u.id, "owner").await;
    // 建立事件需至少一張已核准許可
    permit(&pool, o, "approved", 30).await;
    let (s, v) = post_ev(&pool, &u.token, o, body("花蓮", "2026-10-20")).await;
    assert_eq!(
        (s, v["errors"][0]["pointer"].as_str().unwrap()),
        (StatusCode::UNPROCESSABLE_ENTITY, "/counties")
    );
    let (s, _, _) = call(
        &pool,
        "GET",
        "/relief-events/similar?county=x&date=2026-10-20",
        &ck(&u.token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn other_org_can_attach_site_but_not_edit_event_and_lists_it(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let oa = org(&pool, a.id, "verified").await;
    let ob = org(&pool, b.id, "verified").await;
    member(&pool, oa, a.id, "owner").await;
    member(&pool, ob, b.id, "owner").await;
    let (e, _) = event(&pool, oa).await;
    let (s, _, v) = call(
        &pool,
        "PATCH",
        &format!("/relief-events/{e}"),
        &ck(&b.token),
        Some(json!({"name":"x"})),
    )
    .await;
    assert_eq!(
        (s, v["code"].as_str().unwrap()),
        (StatusCode::FORBIDDEN, "ORG_ROLE_REQUIRED")
    );
    let (s, _, v) = call(
        &pool,
        "PATCH",
        &format!("/relief-events/{e}"),
        &ck(&a.token),
        Some(json!({"name":"新名稱"})),
    )
    .await;
    assert_eq!((s, v["name"].as_str().unwrap()), (StatusCode::OK, "新名稱"));
    let list = |t: String, o: Uuid| {
        let pool = pool.clone();
        async move {
            call(&pool, "GET", &format!("/orgs/{o}/events"), &ck(&t), None)
                .await
                .2
                .as_array()
                .unwrap()
                .len()
        }
    };
    assert_eq!(list(b.token.clone(), ob).await, 0);
    let p = permit(&pool, ob, "approved", 30).await;
    site(&pool, ob, b.id, e, p, "active").await;
    assert_eq!(list(b.token.clone(), ob).await, 1);
    assert_eq!(list(a.token.clone(), oa).await, 1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn merge_moves_sites_and_marks_merged(pool: PgPool) {
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    let p = permit(&pool, o, "approved", 30).await;
    let (e1, _) = event(&pool, o).await;
    let (e2, _) = event(&pool, o).await;
    let w = site(&pool, o, u.id, e1, p, "active").await;
    let (s, _) = merge(&pool, &st.token, e1, e2).await;
    assert_eq!(s, StatusCode::OK);
    let ev: Uuid = sqlx::query_scalar("SELECT event_id FROM wishlists WHERE id=$1")
        .bind(w.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ev, e2);
    let m: Option<Uuid> = sqlx::query_scalar("SELECT merged_into FROM relief_events WHERE id=$1")
        .bind(e1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(m, Some(e2));
    // 已合併者不可再被合併，也不可當目標
    assert_eq!(
        merge(&pool, &st.token, e1, e2).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        merge(&pool, &st.token, e2, e1).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn merge_into_self_422(pool: PgPool) {
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    let (e, _) = event(&pool, o).await;
    assert_eq!(
        merge(&pool, &st.token, e, e).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn concurrent_opposite_merges_no_deadlock(pool: PgPool) {
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    let (a, _) = event(&pool, o).await;
    let (b, _) = event(&pool, o).await;
    let deadlocks = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT deadlocks FROM pg_stat_database WHERE datname=current_database()",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let before = deadlocks().await;
    let (r1, r2) = tokio::join!(merge(&pool, &st.token, a, b), merge(&pool, &st.token, b, a));
    let mut codes = [r1.0.as_u16(), r2.0.as_u16()];
    codes.sort();
    if codes.iter().any(|c| *c >= 500) {
        wait_until("deadlock statistic", || async {
            deadlocks().await > before
        })
        .await;
    }
    let after = deadlocks().await;
    assert_eq!(after, before, "opposite event merges caused a PostgreSQL deadlock: pg_stat_database.deadlocks {before} -> {after}");
    assert_eq!(
        codes,
        [200, 422],
        "opposite merges must yield one 200 and one 422: {codes:?}"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn hide_event_pauses_sites(pool: PgPool) {
    let cdn = common::cdn::init();
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    let p = permit(&pool, o, "approved", 30).await;
    let (e, _) = event(&pool, o).await;
    let w = site(&pool, o, u.id, e, p, "active").await;
    let path = format!("/admin/relief-events/{e}");
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &path,
        &ck(&st.token),
        Some(json!({"moderation_status":"hidden"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &path,
        &ck(&st.token),
        Some(json!({"moderation_status":"hidden","moderation_reason":"不實"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let ss: String = sqlx::query_scalar("SELECT site_status FROM wishlists WHERE id=$1")
        .bind(w.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ss, "paused");
    let os: String = sqlx::query_scalar("SELECT slug::text FROM organizations WHERE id=$1")
        .bind(o)
        .fetch_one(&pool)
        .await
        .unwrap();
    cdn.wait_for_url(&common::cdn::org_url(&os)).await; // 組織頁只列上線據點
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &path,
        &ck(&u.token),
        Some(json!({"moderation_status":"ok"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn merge_into_hidden_422_and_merged_event_not_editable(pool: PgPool) {
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    member(&pool, o, u.id, "owner").await;
    let (e1, _) = event(&pool, o).await;
    let (e2, _) = event(&pool, o).await;
    sqlx::query(
        "UPDATE relief_events SET moderation_status='hidden', moderation_reason='x' WHERE id=$1",
    )
    .bind(e2)
    .execute(&pool)
    .await
    .unwrap();
    let (s, v) = merge(&pool, &st.token, e1, e2).await;
    assert_eq!(
        (s, v["errors"][0]["code"].as_str().unwrap_or("")),
        (StatusCode::UNPROCESSABLE_ENTITY, "EVENT_HIDDEN")
    );
    let (s, _, v) = call(
        &pool,
        "PATCH",
        &format!("/relief-events/{e2}"),
        &ck(&u.token),
        Some(json!({"name":"x"})),
    )
    .await;
    assert_eq!(
        (s, v["code"].as_str().unwrap()),
        (StatusCode::CONFLICT, "EVENT_NOT_EDITABLE")
    );
    sqlx::query("UPDATE relief_events SET merged_into=$2 WHERE id=$1")
        .bind(e1)
        .bind(e2)
        .execute(&pool)
        .await
        .unwrap();
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &format!("/relief-events/{e1}"),
        &ck(&u.token),
        Some(json!({"name":"x"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

async fn set_mod(pool: &PgPool, tok: &str, e: Uuid, status: &str) {
    let (s, _, v) = call(
        pool,
        "PATCH",
        &format!("/admin/relief-events/{e}"),
        &ck(tok),
        Some(json!({"moderation_status": status, "moderation_reason": "不實"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}
async fn site_status(pool: &PgPool, w: Uuid) -> (String, String, bool) {
    sqlx::query_as(
        "SELECT status::text, site_status, event_paused_at IS NOT NULL FROM wishlists WHERE id=$1",
    )
    .bind(w)
    .fetch_one(pool)
    .await
    .unwrap()
}
async fn kind_count(pool: &PgPool, u: Uuid, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id=$1 AND kind=$2")
        .bind(u)
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap()
}
/// GET /orgs/{id}/sites 的 paused_reason，依據點 id 取
async fn reasons(pool: &PgPool, tok: &str, o: Uuid) -> std::collections::HashMap<String, Value> {
    let (s, _, v) = call(pool, "GET", &format!("/orgs/{o}/sites"), &ck(tok), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v.as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_string(),
                r["paused_reason"].clone(),
            )
        })
        .collect()
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn unhide_restores_only_sites_paused_by_takedown(pool: PgPool) {
    let cdn = common::cdn::init();
    let st = staff(&pool, "S").await;
    let (owner, coord, vol) = (
        user(&pool, "O").await,
        user(&pool, "C").await,
        user(&pool, "V").await,
    );
    let o = org(&pool, owner.id, "verified").await;
    member(&pool, o, owner.id, "owner").await;
    member(&pool, o, coord.id, "coordinator").await;
    member(&pool, o, vol.id, "volunteer").await;
    let p = permit(&pool, o, "approved", 30).await;
    let p_exp = permit(&pool, o, "approved", 30).await;
    let (e, _) = event(&pool, o).await;
    let live = site(&pool, o, owner.id, e, p, "active").await;
    let manual = site(&pool, o, owner.id, e, p, "active").await;
    let expiring = site(&pool, o, owner.id, e, p_exp, "active").await;
    sqlx::query("UPDATE wishlists SET site_status='paused' WHERE id=$1")
        .bind(manual.id)
        .execute(&pool)
        .await
        .unwrap();
    // 另一個組織的據點：下架後組織被撤銷 → 取消下架不恢復，等恢復認證時才一併恢復營運
    let o2_owner = user(&pool, "O2").await;
    let o2 = org(&pool, o2_owner.id, "verified").await;
    member(&pool, o2, o2_owner.id, "owner").await;
    let p2 = permit(&pool, o2, "approved", 30).await;
    let revoked = site(&pool, o2, o2_owner.id, e, p2, "active").await;

    set_mod(&pool, &st.token, e, "hidden").await;
    assert_eq!(
        site_status(&pool, live.id).await,
        ("active".into(), "paused".into(), true)
    );
    assert_eq!(
        site_status(&pool, manual.id).await,
        ("active".into(), "paused".into(), false)
    );
    for u in [owner.id, coord.id] {
        assert_eq!(kind_count(&pool, u, "org.event_hidden").await, 1);
    }
    assert_eq!(kind_count(&pool, vol.id, "org.event_hidden").await, 0);
    let r = reasons(&pool, &vol.token, o).await;
    assert_eq!(r[&live.id.to_string()], json!("event_hidden"));
    // 組織成員看得到下架狀態與原因
    let (_, _, evs) = call(
        &pool,
        "GET",
        &format!("/orgs/{o}/events"),
        &ck(&vol.token),
        None,
    )
    .await;
    assert_eq!(
        (
            evs[0]["moderation_status"].clone(),
            evs[0]["moderation_reason"].clone()
        ),
        (json!("hidden"), json!("不實"))
    );

    sqlx::query(
        "UPDATE org_permits SET valid_to=(now() AT TIME ZONE 'Asia/Taipei')::date-1 WHERE id=$1",
    )
    .bind(p_exp)
    .execute(&pool)
    .await
    .unwrap();
    let (s, _, b) = call(
        &pool,
        "POST",
        &format!("/admin/orgs/{o2}/review"),
        &ck(&st.token),
        Some(json!({"decision":"reject","note":"組織資格已失效"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        reasons(&pool, &o2_owner.token, o2).await[&revoked.id.to_string()],
        json!("revoked")
    );

    let o_slug: String = sqlx::query_scalar("SELECT slug::text FROM organizations WHERE id=$1")
        .bind(o)
        .fetch_one(&pool)
        .await
        .unwrap();
    let org_purges = || cdn.requests_for_url(&common::cdn::org_url(&o_slug)).len();
    cdn.wait_for_url(&common::cdn::org_url(&o_slug)).await; // 下架那次
    let before = org_purges();
    set_mod(&pool, &st.token, e, "ok").await;
    assert_eq!(
        site_status(&pool, live.id).await,
        ("active".into(), "active".into(), false)
    );
    assert_eq!(
        site_status(&pool, manual.id).await,
        ("active".into(), "paused".into(), false),
        "下架前已手動暫停的據點不恢復"
    );
    assert_eq!(
        site_status(&pool, expiring.id).await,
        ("active".into(), "paused".into(), false),
        "許可過期不恢復、標記清除"
    );
    assert_eq!(
        site_status(&pool, revoked.id).await,
        ("draft".into(), "paused".into(), true),
        "撤銷中的據點不恢復、標記留給恢復認證"
    );
    wait_until("org page purge after unhide", || async {
        org_purges() > before
    })
    .await;
    for u in [owner.id, coord.id] {
        assert_eq!(kind_count(&pool, u, "org.event_restored").await, 1);
    }
    assert_eq!(kind_count(&pool, vol.id, "org.event_restored").await, 0);
    assert_eq!(
        kind_count(&pool, o2_owner.id, "org.event_restored").await,
        0
    );
    let n: i64 = sqlx::query_scalar("SELECT (payload->>'restored')::int8 FROM notifications WHERE user_id=$1 AND kind='org.event_restored'")
        .bind(owner.id).fetch_one(&pool).await.unwrap();
    assert_eq!(n, 1);
    let r = reasons(&pool, &owner.token, o).await;
    assert_eq!(r[&live.id.to_string()], Value::Null);
    assert_eq!(r[&manual.id.to_string()], Value::Null, "手動暫停");
    assert_eq!(r[&expiring.id.to_string()], json!("permit"));

    // 恢復認證：事件已取消下架，撤銷前因下架暫停的據點一併恢復營運
    let (s, _, b) = call(
        &pool,
        "POST",
        &format!("/admin/orgs/{o2}/restore"),
        &ck(&st.token),
        Some(json!({"reason":"誤判"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        site_status(&pool, revoked.id).await,
        ("active".into(), "active".into(), false)
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn unhide_waits_on_org_lock_then_sees_revocation(pool: PgPool) {
    let st = staff(&pool, "S").await;
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    let p = permit(&pool, o, "approved", 30).await;
    let (e, _) = event(&pool, o).await;
    let w = site(&pool, o, u.id, e, p, "active").await;
    set_mod(&pool, &st.token, e, "hidden").await;
    let mut tx = pool.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT id FROM organizations WHERE id=$1 FOR UPDATE")
        .bind(o)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let (p2, tok) = (pool.clone(), st.token.clone());
    let h = tokio::spawn(async move { set_mod(&p2, &tok, e, "ok").await });
    wait_for_blocked(&pool, pid, 1).await;
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(o)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    h.await.unwrap();
    assert_eq!(
        site_status(&pool, w.id).await.1,
        "paused",
        "restored a site of a concurrently revoked org"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn create_event_is_rate_limited_per_user(pool: PgPool) {
    let u = user(&pool, "A").await;
    let o = org(&pool, u.id, "verified").await;
    member(&pool, o, u.id, "owner").await;
    // 建立事件需至少一張已核准許可
    permit(&pool, o, "approved", 30).await;
    // 預填：本小時已用 10 次 → 第 11 次 429
    sqlx::query("INSERT INTO rate_limits (key, window_start, count) VALUES ($1, to_timestamp(floor(extract(epoch FROM now()) / 3600) * 3600), 10)")
        .bind(format!("org-event:{}", u.id)).execute(&pool).await.unwrap();
    let (s, v) = post_ev(&pool, &u.token, o, body("花蓮縣", "2026-10-20")).await;
    assert_eq!(
        (s, v["code"].as_str().unwrap()),
        (StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED")
    );
}
