//! 建立者被停權時，組織據點的公開 SSE 不 404（個人清單仍 404）。獨立檔案：dashboard::BUS 為 process-wide，SSE 測試各自一個 binary。
mod common;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::*;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrations = "../../db/migrations")]
async fn blocked_creator_site_sse_ok_personal_404(pool: PgPool) {
    let c = user(&pool, "c").await;
    let o = org(&pool, c.id, "verified").await;
    member(&pool, o, c.id, "owner").await;
    let p = permit(&pool, o, "approved", 30).await;
    let (e, _) = event(&pool, o).await;
    let s = site(&pool, o, c.id, e, p, "active").await;
    let personal = wishlist(&pool, c.id, ListOpts::default()).await;
    sqlx::query("UPDATE users SET blocked_at = now() WHERE id=$1")
        .bind(c.id)
        .execute(&pool)
        .await
        .unwrap();
    for (slug, want) in [
        (&s.slug, StatusCode::OK),
        (&personal.slug, StatusCode::NOT_FOUND),
    ] {
        let req = Request::builder()
            .uri(format!("/api/v1/public/wishlists/{slug}/events"))
            .body(Body::empty())
            .unwrap();
        let res = test_app(&pool).oneshot(req).await.unwrap();
        assert_eq!(res.status(), want, "{slug}");
    }
}
