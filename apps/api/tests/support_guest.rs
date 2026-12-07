mod common;

use axum::{http::StatusCode, routing::post, Json, Router};
use common::{call, Resp};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;
use wishly_api::config::{self, Config};

const ACCESS: &str = "/public/support-requests/access";
const EXCHANGE: &str = "/public/support-requests/access/exchange";

async fn request_link(pool: &PgPool, id: Uuid, email: &str) -> Resp {
    call(
        pool,
        "POST",
        ACCESS,
        &[],
        Some(json!({"id":id, "email":email})),
    )
    .await
}

async fn exchange(pool: &PgPool, id: Uuid, proof: &str) -> Resp {
    call(
        pool,
        "POST",
        EXCHANGE,
        &[],
        Some(json!({"id":id, "proof":proof})),
    )
    .await
}

async fn ticket(pool: &PgPool, email: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO support_requests(contact_email,category,body) VALUES ($1,'other','private ticket') RETURNING id")
        .bind(email).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn email_proof_and_session_are_scoped_and_expire(pool: PgPool) {
    // Capture the real outbound mail in this test binary without a Mailpit dependency.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::dev();
    cfg.cf_account_id = Some("test".into());
    cfg.cf_email_api_token = Some("test".into());
    cfg.cf_api_base = format!("http://{}", listener.local_addr().unwrap());
    config::init(cfg);
    let (tx, mut mail) = tokio::sync::mpsc::unbounded_channel();
    let server = Router::new().route(
        "/accounts/test/email/sending/send",
        post(move |Json(v): Json<Value>| {
            let tx = tx.clone();
            async move {
                tx.send(v).unwrap();
                Json(json!({"success":true}))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });

    let id = ticket(&pool, "guest@example.com").await;
    let other = ticket(&pool, "guest@example.com").await;
    assert_eq!(
        request_link(&pool, id, "guest@example.com,second@example.com")
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let path = format!("/public/support-requests/{id}");
    let foreign = format!("/public/support-requests/{other}");
    sqlx::query("UPDATE system_flags SET value = 'true' WHERE key = 'read_only'")
        .execute(&pool)
        .await
        .unwrap();
    for (target, email) in [
        (id, "wrong@example.com"),
        (Uuid::new_v4(), "guest@example.com"),
        (id, "Guest@Example.com"),
    ] {
        let (status, _, body) = request_link(&pool, target, email).await;
        assert_eq!((status, body), (StatusCode::NO_CONTENT, Value::Null));
    }
    let msg = tokio::time::timeout(Duration::from_secs(5), mail.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(msg["to"], "guest@example.com");
    let body = msg["text"].as_str().unwrap();
    assert!(!body.contains("private ticket") && !body.contains("historical note"));
    let prefix = format!(
        "{}/support#support_id={id}&support_proof=",
        config::get().app_url
    );
    let proof = body.lines().last().unwrap().strip_prefix(&prefix).unwrap();
    assert_eq!(
        call(&pool, "GET", &path, &[], None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(exchange(&pool, other, proof).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        exchange(&pool, id, "wrong-proof").await.0,
        StatusCode::NOT_FOUND,
        "錯誤的驗證碼不可換到工作階段"
    );
    let (first, second) = tokio::join!(exchange(&pool, id, proof), exchange(&pool, id, proof));
    let (used, replay) = if first.0 == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(used.0, StatusCode::OK);
    assert_eq!(replay.0, StatusCode::NOT_FOUND, "驗證連結只能使用一次");
    let headers = [(
        "x-support-token",
        used.2["token"].as_str().unwrap().to_owned(),
    )];
    assert_eq!(
        call(&pool, "GET", &foreign, &headers, None).await.0,
        StatusCode::NOT_FOUND
    );
    let messages = format!("{path}/messages");
    let foreign_messages = format!("{foreign}/messages");
    let body =
        Some(json!({"body":"a follow-up","attachment":{"name":"note.pdf","data":"JVBERi0="}}));
    assert_eq!(
        call(&pool, "GET", &path, &headers, None).await.0,
        StatusCode::OK
    );
    let blocked = call(&pool, "POST", &messages, &headers, body.clone()).await;
    assert_eq!(blocked.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(blocked.2["code"], "READ_ONLY_MODE");
    sqlx::query("UPDATE system_flags SET value = 'false' WHERE key = 'read_only'")
        .execute(&pool)
        .await
        .unwrap();
    let (status, _, message) = call(&pool, "POST", &messages, &headers, body.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{message}");
    let (_, _, thread) = call(&pool, "GET", &messages, &headers, None).await;
    assert_eq!(thread["data"][0]["body"], "a follow-up");
    assert_eq!(thread["data"][0]["side"], "requester");
    let attachment = format!("/{}/attachment", message["id"].as_str().unwrap());
    assert_eq!(
        call(
            &pool,
            "GET",
            &format!("{messages}{attachment}"),
            &headers,
            None
        )
        .await
        .2["data"],
        "JVBERi0="
    );
    for (method, uri, body) in [
        ("GET", foreign_messages.clone(), None),
        ("POST", foreign_messages.clone(), body),
        ("GET", format!("{foreign_messages}{attachment}"), None),
    ] {
        assert_eq!(
            call(&pool, method, &uri, &headers, body).await.0,
            StatusCode::NOT_FOUND
        );
    }
    sqlx::query("UPDATE support_requests SET status='closed', reply='staff-only historical note', handled_at=now() WHERE id=$1")
        .bind(id).execute(&pool).await.unwrap();
    let (status, meta, detail) = call(&pool, "GET", &path, &headers, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meta["cache-control"], "no-store");
    assert_eq!(detail["body"], "private ticket");
    assert_eq!(detail["status"], "closed");
    assert_eq!(detail["reply"], Value::Null);
    for field in ["handled_by", "contact_email", "guest_session_hash"] {
        assert!(detail.get(field).is_none());
    }
    sqlx::query("UPDATE support_requests SET reply='visible reply', reply_shared=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(&pool, "GET", &path, &headers, None).await.2["reply"],
        "visible reply"
    );
    sqlx::query("UPDATE support_requests SET guest_session_until=now(), guest_proof_hash=$2, guest_proof_until=now() WHERE id=$1")
        .bind(id).bind(wishly_api::session::hash_token(proof)).execute(&pool).await.unwrap();
    assert_eq!(
        exchange(&pool, id, proof).await.0,
        StatusCode::NOT_FOUND,
        "過期的驗證連結不可使用"
    );
    assert_eq!(
        call(&pool, "GET", &path, &headers, None).await.0,
        StatusCode::NOT_FOUND,
        "過期的工作階段不可使用"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn access_requests_limit_ip_and_recipient(pool: PgPool) {
    let email = "limited@example.com";
    let id = ticket(&pool, email).await;
    let key = format!(
        "support_mail:{}",
        hex::encode(wishly_api::session::hash_token(email))
    );
    for _ in 0..3 {
        assert!(wishly_api::ratelimit::allow(&pool, &key, 3, 3600)
            .await
            .unwrap());
    }
    assert_eq!(
        request_link(&pool, id, email).await.0,
        StatusCode::NO_CONTENT
    );
    assert!(sqlx::query_scalar::<_, bool>(
        "SELECT guest_proof_hash IS NULL FROM support_requests WHERE id=$1"
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap());
    for _ in 1..30 {
        assert_eq!(
            request_link(&pool, id, "other@example.com").await.0,
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        request_link(&pool, id, email).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}
