//! LISTEN 連線斷掉期間的 NOTIFY 會遺失：重連後公開頁 SSE 與站內串流都要主動重查。
//! dashboard 的 BUS 是綁第一個 pool 的全域單例，所以這個檔案只放一個 #[sqlx::test]。
mod common;
use axum::{body::Body, http::Request};
use common::*;
use http_body_util::BodyExt;
use sqlx::PgPool;
use std::time::Duration;
use tower::ServiceExt;

async fn read_until(body: &mut Body, needle: &str) -> String {
    let mut got = String::new();
    while !got.contains(needle) {
        let f = tokio::time::timeout(Duration::from_secs(10), body.frame())
            .await
            .unwrap_or_else(|_| panic!("沒等到 {needle}：{got}"))
            .unwrap()
            .unwrap();
        got.push_str(&String::from_utf8_lossy(f.data_ref().unwrap()));
    }
    got
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn listener_loss_resyncs_subscribers(pool: PgPool) {
    wishly_api::config::init(wishly_api::config::Config::dev());
    let u = user(&pool, "o").await;
    let (_, slug, item) = claimed_wishlist(&pool, u.id, false, 30, 2, 1).await;
    let open = |req: axum::http::request::Builder| {
        let app = test_app(&pool);
        async move {
            let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.status(), 200);
            res.into_body()
        }
    };
    let mut public =
        open(Request::builder().uri(format!("/api/v1/public/wishlists/{slug}/events"))).await;
    let mut inbox = open(
        Request::builder()
            .uri("/api/v1/me/notifications/stream")
            .header("cookie", format!("ws_session={}", u.token)),
    )
    .await;
    read_until(&mut inbox, "retry").await;
    // 不發 NOTIFY 就改資料，再砍掉 LISTEN 連線
    sqlx::query("UPDATE wishlist_items SET qty_claimed = 2 WHERE id = $1")
        .bind(item)
        .execute(&pool)
        .await
        .unwrap();
    let killed: Vec<bool> = sqlx::query_scalar(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
          WHERE datname = current_database() AND query ILIKE 'LISTEN%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(killed, [true]);
    let got = read_until(&mut public, "wishlist.updated").await;
    assert!(got.contains("\"qty_claimed\":2"), "{got}");
    read_until(&mut inbox, "event: inbox").await;
}
