//! 組織據點不依賴建立者（owner_id）的個人帳號狀態：建立者停權時公開頁 / 支持對象 / 捐助紀錄仍正常，個人清單不放寬。
mod common;
use axum::http::StatusCode;
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// verified 組織 + 建立者 + 上線據點（含一個品項）
async fn setup(pool: &PgPool) -> (TestUser, Uuid, TestList, Uuid) {
    let c = user(pool, "建立者小美").await;
    sqlx::query("UPDATE users SET handle='creator' WHERE id=$1")
        .bind(c.id)
        .execute(pool)
        .await
        .unwrap();
    let o = org(pool, c.id, "verified").await;
    member(pool, o, c.id, "owner").await;
    let p = permit(pool, o, "approved", 30).await;
    let (e, _) = event(pool, o).await;
    let s = site(pool, o, c.id, e, p, "active").await;
    let it: Uuid = sqlx::query_scalar("INSERT INTO wishlist_items(wishlist_id,title,qty_needed,category,urgency) VALUES($1,'礦泉水',10,'water','high') RETURNING id")
        .bind(s.id).fetch_one(pool).await.unwrap();
    (c, o, s, it)
}

async fn block(pool: &PgPool, u: Uuid) {
    sqlx::query("UPDATE users SET blocked_at = now() WHERE id=$1")
        .bind(u)
        .execute(pool)
        .await
        .unwrap();
}

async fn get(pool: &PgPool, path: &str, h: &Hdr) -> (StatusCode, Value) {
    let (s, _, v) = call(pool, "GET", path, h, None).await;
    (s, v)
}

/// 用 claim 建立捐助者並給 handle；回 (token, claim id)
async fn donor(pool: &PgPool, item: Uuid) -> (String, Uuid) {
    let (tok, cid) = user_claim(pool, item, 1).await;
    sqlx::query("UPDATE claims SET visibility='public' WHERE id=$1")
        .bind(cid)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE users SET handle='donor' WHERE id=(SELECT user_id FROM claims WHERE id=$1)",
    )
    .bind(cid)
    .execute(pool)
    .await
    .unwrap();
    (tok, cid)
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn blocked_creator_site_still_public_personal_list_not(pool: PgPool) {
    let (c, o, s, _) = setup(&pool).await;
    let personal = wishlist(&pool, c.id, ListOpts::default()).await;
    block(&pool, c.id).await;
    let (st, v) = get(&pool, &format!("/public/wishlists/{}", s.slug), &vec![]).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, _) = get(
        &pool,
        &format!("/public/wishlists/{}", personal.slug),
        &vec![],
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // 組織被撤銷後：事件頁不再列出據點（LIVE_SITE 把關沒被拿掉），分享頁標示 verified=false
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(o)
    .execute(&pool)
    .await
    .unwrap();
    let (_, v) = get(&pool, "/public/relief-events", &vec![]).await;
    assert!(v["events"].as_array().unwrap().is_empty(), "{v}");
    let (_, v) = get(&pool, &format!("/public/wishlists/{}", s.slug), &vec![]).await;
    assert_eq!(v["org"]["verified"], false, "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn blocked_creator_site_can_be_support_target(pool: PgPool) {
    let (c, _, s, _) = setup(&pool).await;
    let personal = wishlist(&pool, c.id, ListOpts::default()).await;
    let a = user(&pool, "a").await;
    let mine = wishlist(&pool, a.id, ListOpts::default()).await;
    block(&pool, c.id).await;
    for (slug, want) in [
        (&s.slug, StatusCode::CREATED),
        (&personal.slug, StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let (st, _, v) = call(
            &pool,
            "POST",
            &format!("/wishlists/{}/items", mine.id),
            &ck(&a.token),
            Some(json!({ "title": "支持", "funding_mode": "support", "support_slug": slug })),
        )
        .await;
        assert_eq!(st, want, "{v}");
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn profile_donation_to_site_shows_org_not_creator(pool: PgPool) {
    let (c, o, s, it) = setup(&pool).await;
    donor(&pool, it).await;
    let (org_name, org_slug): (String, String) =
        sqlx::query_as("SELECT display_name, slug::text FROM organizations WHERE id=$1")
            .bind(o)
            .fetch_one(&pool)
            .await
            .unwrap();
    // 建立者停權也照樣列出
    block(&pool, c.id).await;
    let (st, v) = get(&pool, "/users/donor", &vec![]).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let w = &v["donations"][0]["wishlist"];
    assert_eq!(w["slug"], s.slug, "{v}");
    assert_eq!(w["org"], json!({"name": org_name, "slug": org_slug}));
    assert!(w["owner"].is_null(), "{v}");
    let raw = v.to_string();
    assert!(
        !raw.contains("建立者小美") && !raw.contains("creator"),
        "{raw}"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn profile_donation_to_personal_list_unchanged(pool: PgPool) {
    let o = user(&pool, "Owner").await;
    sqlx::query("UPDATE users SET handle='owner' WHERE id=$1")
        .bind(o.id)
        .execute(&pool)
        .await
        .unwrap();
    let w = wishlist(&pool, o.id, ListOpts::default()).await;
    let it = item(&pool, w.id, "x", 2).await;
    donor(&pool, it).await;
    let (_, v) = get(&pool, "/users/donor", &vec![]).await;
    let x = &v["donations"][0]["wishlist"];
    assert_eq!(x["owner"]["handle"], "owner", "{v}");
    assert!(x["org"].is_null(), "{v}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn friend_feed_delivered_site_shows_org_not_creator(pool: PgPool) {
    let (c, o, _, it) = setup(&pool).await;
    let (tok, cid) = donor(&pool, it).await;
    sqlx::query("UPDATE claims SET status='delivered', delivered_at=now() WHERE id=$1")
        .bind(cid)
        .execute(&pool)
        .await
        .unwrap();
    block(&pool, c.id).await;
    let org_slug: String = sqlx::query_scalar("SELECT slug::text FROM organizations WHERE id=$1")
        .bind(o)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (st, v) = get(&pool, "/friends/feed", &ck(&tok)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let e = v["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "delivered")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(e["org_slug"], org_slug);
    assert_eq!(e["owner"]["display_name"], "測試協會");
    assert!(
        e["owner"]["id"].is_null() && e["owner"]["handle"].is_null(),
        "{e}"
    );
    assert!(!v.to_string().contains("建立者小美"));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn revoked_org_site_not_support_target(pool: PgPool) {
    let (_, o, s, _) = setup(&pool).await;
    let a = user(&pool, "a").await;
    let mine = wishlist(&pool, a.id, ListOpts::default()).await;
    sqlx::query(
        "UPDATE organizations SET verification_status='rejected', verified_at=NULL WHERE id=$1",
    )
    .bind(o)
    .execute(&pool)
    .await
    .unwrap();
    let (st, _, v) = call(
        &pool,
        "POST",
        &format!("/wishlists/{}/items", mine.id),
        &ck(&a.token),
        Some(json!({ "title": "支持", "funding_mode": "support", "support_slug": s.slug })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}
