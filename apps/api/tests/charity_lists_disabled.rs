//! CHARITY_LISTS_ENABLED 關閉（ORGS 開）時退回今天的行為。config 為全域單例，所以獨立成一個 binary
//! （比照 report_org_gate.rs）；開關開啟的案例在 org_general_lists.rs / org_review.rs / org_apply.rs。
mod common;
use axum::http::StatusCode;
use common::{call, ck, event, general_site, member, permit, staff, user};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

fn off() {
    wishly_api::config::init(wishly_api::config::Config {
        charity_lists_enabled: false,
        ..wishly_api::config::Config::dev()
    });
}

async fn review(pool: &PgPool, st: &str, o: Uuid) -> (StatusCode, Value) {
    let (s, _, b) = call(
        pool,
        "POST",
        &format!("/admin/orgs/{o}/review"),
        &ck(st),
        Some(json!({"decision":"approve"})),
    )
    .await;
    (s, b)
}

/// 搬自 org_review::approve_requires_approved_permit
#[sqlx::test(migrations = "../../db/migrations")]
async fn approve_requires_approved_permit(pool: PgPool) {
    off();
    let owner = user(&pool, "owner").await;
    let st = staff(&pool, "staff").await.token;
    let o = common::org(&pool, owner.id, "pending").await;
    let p = common::permit(&pool, o, "pending", 30).await;
    let (s, b) = review(&pool, &st, o).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("PERMIT_REQUIRED")),
        "{b}"
    );
    let (s, _, b) = call(
        &pool,
        "POST",
        &format!("/admin/permits/{p}/review"),
        &ck(&st),
        Some(json!({"decision":"approve"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, b) = review(&pool, &st, o).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["verification_status"], "verified");
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action IN ('org.review','permit.review')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 2);
}

/// 搬自 org_review::approve_rejects_expired_permit
#[sqlx::test(migrations = "../../db/migrations")]
async fn approve_rejects_expired_permit(pool: PgPool) {
    off();
    let owner = user(&pool, "owner").await;
    let st = staff(&pool, "staff").await.token;
    let o = common::org(&pool, owner.id, "pending").await;
    common::permit(&pool, o, "approved", -1).await;
    let (s, b) = review(&pool, &st, o).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("PERMIT_REQUIRED")),
        "{b}"
    );
    common::permit(&pool, o, "approved", 30).await;
    assert_eq!(review(&pool, &st, o).await.0, StatusCode::OK);
}

/// 搬自 org_apply::submit_requires_fields_documents_permit 的許可段
#[sqlx::test(migrations = "../../db/migrations")]
async fn submit_requires_a_permit(pool: PgPool) {
    off();
    let u = user(&pool, "A").await;
    let (_, _, v) = call(
        &pool,
        "POST",
        "/orgs",
        &ck(&u.token),
        Some(json!({"legal_name":"某某協會","display_name":"某協會","org_type":"association","tax_id":"12345675",
            "registration_no":"REG-9","authority":"內政部","rep_name":"代表","contact_name":"聯絡","contact_phone":"0912345678",
            "public_email":"a@example.com"})),
    )
    .await;
    let id: Uuid = v["id"].as_str().unwrap().parse().unwrap();
    sqlx::query("INSERT INTO org_documents(org_id,kind,object_key,content_type,size_bytes,uploaded_by) VALUES($1,'registration','k','application/pdf',1,$2)")
        .bind(id).bind(u.id).execute(&pool).await.unwrap();
    let uri = format!("/orgs/{id}/submit");
    let (s, _, e) = call(&pool, "POST", &uri, &ck(&u.token), None).await;
    assert_eq!(
        (s, e["errors"][0]["pointer"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("/permits")),
        "{e}"
    );
    permit(&pool, id, "pending", 30).await;
    let (s, _, e) = call(&pool, "POST", &uri, &ck(&u.token), None).await;
    assert_eq!(s, StatusCode::OK, "{e}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn general_list_create_is_422_event_id_required(pool: PgPool) {
    off();
    let owner = user(&pool, "owner").await;
    let o = common::org(&pool, owner.id, "verified").await;
    member(&pool, o, owner.id, "owner").await;
    let (s, _, e) = call(
        &pool,
        "POST",
        &format!("/orgs/{o}/sites"),
        &ck(&owner.token),
        Some(
            json!({"title":"常態物資","site_address":"花蓮縣光復鄉中山路一號",
            "recipient_name":"王小明","recipient_phone":"0912-345-678"}),
        ),
    )
    .await;
    assert_eq!(
        (
            s,
            e["errors"][0]["pointer"].as_str(),
            e["errors"][0]["code"].as_str()
        ),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("/event_id"),
            Some("REQUIRED")
        ),
        "{e}"
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM wishlists WHERE type='relief'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// 開關只擋「新增」：已存在的公益清單照常上線、暫停、編輯；救災據點建立不受影響
#[sqlx::test(migrations = "../../db/migrations")]
async fn existing_general_list_still_works_and_relief_sites_still_create(pool: PgPool) {
    off();
    let owner = user(&pool, "owner").await;
    let o = common::org(&pool, owner.id, "verified").await;
    member(&pool, o, owner.id, "owner").await;
    let g = general_site(&pool, o, owner.id, "draft").await;
    common::relief_item(&pool, g.id, 5).await;
    for patch in [
        json!({"status":"active"}),
        json!({"site_status":"paused"}),
        json!({"site_status":"active"}),
    ] {
        let (s, _, b) = call(
            &pool,
            "PATCH",
            &format!("/wishlists/{}", g.id),
            &ck(&owner.token),
            Some(patch.clone()),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{patch} {b}");
    }
    let p = permit(&pool, o, "approved", 30).await;
    let (ev, _) = event(&pool, o).await;
    let (s, _, b) = call(
        &pool,
        "POST",
        &format!("/orgs/{o}/sites"),
        &ck(&owner.token),
        Some(json!({"title":"據點","event_id":ev,"permit_id":p,"site_address":"花蓮縣光復鄉中山路一號",
            "recipient_name":"王小明","recipient_phone":"0912-345-678"})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn public_status_reports_flag_off(pool: PgPool) {
    off();
    let (s, _, b) = call(&pool, "GET", "/public/status", &[], None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["charity_lists_enabled"], false, "{b}");
    assert_eq!(b["orgs_enabled"], true);
}
