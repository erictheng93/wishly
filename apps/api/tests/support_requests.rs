//! 客服工單（#92）：會員 / 未登入建立、驗證、上限、後台列表與回覆、通知、稽核、帳號刪除與保留期。
mod common;
use axum::http::StatusCode;
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

fn req(category: &str, body: &str) -> Option<Value> {
    Some(json!({ "category": category, "body": body }))
}

async fn create(pool: &PgPool, tok: &str, body: Option<Value>) -> Resp {
    call(pool, "POST", "/me/support-requests", &ck(tok), body).await
}

async fn create_public(pool: &PgPool, ip: &str, body: Value) -> Resp {
    let mut r = request("POST", "/api/v1/public/support-requests", &[], Some(body));
    r.extensions_mut()
        .insert(axum::extract::ConnectInfo::<std::net::SocketAddr>(
            format!("{ip}:1").parse().unwrap(),
        ));
    call_request(&test_app(pool), r).await
}

async fn set_roles(pool: &PgPool, id: Uuid, roles: &[&str]) {
    let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
    sqlx::query("UPDATE users SET staff_roles = $2 WHERE id = $1")
        .bind(id)
        .bind(&roles)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn member_create_validate_and_list_own(pool: PgPool) {
    let a = user(&pool, "a").await;
    let b = user(&pool, "b").await;
    // 錢包凍結也能送出
    sqlx::query("INSERT INTO point_wallets(user_id,status) VALUES ($1,'frozen')")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    let (st, _, v) = create(&pool, &a.token, req("wallet", "  錢包被凍結了  ")).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(
        (v["status"].as_str(), v["body"].as_str()),
        (Some("open"), Some("錢包被凍結了"))
    );
    assert!(v.get("handled_by").is_none());

    // 未登入 401
    let (st, _, _) = call(
        &pool,
        "POST",
        "/me/support-requests",
        &[],
        req("other", "x"),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // 類別、空內文、過長、未知欄位
    for body in [
        req("nope", "x"),
        req("other", "   "),
        req("other", &"字".repeat(2001)),
        Some(json!({"category":"other","body":"x","extra":1})),
    ] {
        let (st, _, v) = create(&pool, &a.token, body).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }
    // 他人的清單 / 儲值單 → 422；自己的可以
    let other_wl = wishlist(&pool, b.id, ListOpts::default()).await;
    let own_wl = wishlist(&pool, a.id, ListOpts::default()).await;
    let other_tp = topup_credit(&pool, b.id, 100).await;
    for body in [
        json!({"category":"wishlist","body":"x","wishlist_id": other_wl.id}),
        json!({"category":"wishlist","body":"x","wishlist_id": Uuid::new_v4()}),
        json!({"category":"payment","body":"x","topup_id": other_tp}),
    ] {
        let (st, _, v) = create(&pool, &a.token, Some(body)).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }
    let own_tp = topup_credit(&pool, a.id, 100).await;
    let (st, _, v) = create(
        &pool,
        &a.token,
        Some(json!({"category":"wishlist","body":"清單問題","wishlist_id": own_wl.id, "topup_id": own_tp})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{v}");

    // 只看得到自己的，新到舊
    create(&pool, &b.token, req("other", "b 的")).await;
    let (st, _, v) = call(&pool, "GET", "/me/support-requests", &ck(&a.token), None).await;
    assert_eq!(st, StatusCode::OK);
    let rows = v["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["body"], "清單問題");
    assert!(rows.iter().all(|r| r["body"] != "b 的"));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn member_open_limit(pool: PgPool) {
    let a = user(&pool, "a").await;
    for i in 0..5 {
        let (st, _, _) = create(&pool, &a.token, req("other", &format!("#{i}"))).await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (st, _, v) = create(&pool, &a.token, req("other", "第六筆")).await;
    assert_eq!(
        (st, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("SUPPORT_OPEN_LIMIT"))
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn admin_list_reply_roles_notify_audit(pool: PgPool) {
    let a = user(&pool, "a").await;
    let admin = staff(&pool, "admin").await;
    let fin = staff(&pool, "fin").await;
    let sup = staff(&pool, "sup").await;
    set_roles(&pool, fin.id, &["finance"]).await;
    set_roles(&pool, sup.id, &["support"]).await;
    let (_, _, t1) = create(&pool, &a.token, req("account", "會員的祕密內文")).await;
    let (_, _, t2) = create(&pool, &a.token, req("other", "第二筆")).await;
    let (st, _, _) = create_public(
        &pool,
        "10.1.0.1",
        json!({"email":"Guest@Example.com","category":"account","body":"被停權了"}),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // 一般使用者不能看後台；finance 可讀
    let (st, _, _) = call(&pool, "GET", "/admin/support-requests", &ck(&a.token), None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, v) = call(
        &pool,
        "GET",
        "/admin/support-requests?status=open",
        &ck(&fin.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v["data"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let member = rows.iter().find(|r| r["id"] == t1["id"]).unwrap();
    assert_eq!(member["kind"], "member");
    assert_eq!(member["user"]["id"], json!(a.id));
    assert!(member["user"].get("email").is_none() && member["contact_email"].is_null());
    let guest = rows.iter().find(|r| r["kind"] == "guest").unwrap();
    assert_eq!(guest["contact_email"], "guest@example.com");
    assert!(guest["user"].is_null());
    let (st, _, _) = call(
        &pool,
        "GET",
        "/admin/support-requests?status=bad",
        &ck(&fin.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // 後台待辦計數：會員與未登入合計
    let (_, _, s) = call(&pool, "GET", "/admin/stats", &ck(&fin.token), None).await;
    assert_eq!(s["open_support_requests"], 3);

    // finance 不能回覆；support 與 admin 可以
    let path = |v: &Value| format!("/admin/support-requests/{}", v["id"].as_str().unwrap());
    let body = Some(json!({"reply":"已協助處理"}));
    let (st, _, _) = call(&pool, "PATCH", &path(&t1), &ck(&fin.token), body.clone()).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = call(
        &pool,
        "PATCH",
        &path(&t1),
        &ck(&sup.token),
        Some(json!({"reply":"  "})),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _, v) = call(&pool, "PATCH", &path(&t1), &ck(&sup.token), body.clone()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        (v["status"].as_str(), v["reply"].as_str()),
        (Some("closed"), Some("已協助處理"))
    );
    let (st, _, v) = call(&pool, "PATCH", &path(&t1), &ck(&admin.token), body.clone()).await;
    assert_eq!(
        (st, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("INVALID_STATE_TRANSITION"))
    );
    let (st, _, _) = call(&pool, "PATCH", &path(&t2), &ck(&admin.token), body.clone()).await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = call(
        &pool,
        "PATCH",
        &format!("/admin/support-requests/{}", Uuid::new_v4()),
        &ck(&admin.token),
        body.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = call(&pool, "PATCH", &path(guest), &ck(&sup.token), body.clone()).await;
    assert_eq!(st, StatusCode::OK);

    // 使用者看得到回覆、看不到 handled_by
    let (_, _, v) = call(&pool, "GET", "/me/support-requests", &ck(&a.token), None).await;
    let mine = v["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == t1["id"])
        .unwrap()
        .clone();
    assert_eq!(
        (mine["status"].as_str(), mine["reply"].as_str()),
        (Some("closed"), Some("已協助處理"))
    );
    assert!(mine["handled_at"].is_string() && mine.get("handled_by").is_none());

    // 會員工單各一則 support.replied（payload 不含回覆），匿名工單不發
    let (n, all): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE user_id = $1 AND payload::text NOT LIKE '%已協助%'), count(*) FROM notifications WHERE kind = 'support.replied'")
        .bind(a.id).fetch_one(&pool).await.unwrap();
    assert_eq!((n, all), (2, 2));

    // 稽核 diff 不含內文、回覆、Email
    let diffs: Vec<String> = sqlx::query_scalar(
        "SELECT diff::text FROM audit_logs WHERE action = 'support_request.reply'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(diffs.len(), 3);
    assert!(
        diffs.iter().all(|d| !d.contains("祕密")
            && !d.contains("已協助")
            && !d.contains("@")
            && d.contains("closed")),
        "{diffs:?}"
    );

    let (_, _, v) = call(
        &pool,
        "GET",
        "/admin/support-requests?status=closed",
        &ck(&fin.token),
        None,
    )
    .await;
    assert_eq!(v["data"].as_array().unwrap().len(), 3);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn public_create_rules(pool: PgPool) {
    let existing = user(&pool, "existing").await;
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(existing.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let ok = |e: &str| json!({"email": e, "category": "account", "body": "我被停權了"});

    let (st, _, v1) = create_public(&pool, "10.2.0.1", ok("nobody@example.com")).await;
    assert_eq!(st, StatusCode::CREATED);
    // 已註冊的 Email：回應形狀相同、不掛 user_id
    let (st, _, v2) = create_public(&pool, "10.2.0.2", ok(&email)).await;
    assert_eq!(st, StatusCode::CREATED);
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&v1), keys(&v2));
    let (uid, ce): (Option<Uuid>, Option<String>) =
        sqlx::query_as("SELECT user_id, contact_email FROM support_requests WHERE id = $1")
            .bind(Uuid::parse_str(v2["id"].as_str().unwrap()).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((uid, ce), (None, Some(email.clone())));
    // 已登入的 cookie 也不會被讀
    let mut r = request(
        "POST",
        "/api/v1/public/support-requests",
        &ck(&existing.token),
        Some(ok("c@example.com")),
    );
    r.extensions_mut()
        .insert(axum::extract::ConnectInfo::<std::net::SocketAddr>(
            "10.2.0.3:1".parse().unwrap(),
        ));
    let (st, _, v) = call_request(&test_app(&pool), r).await;
    assert_eq!(st, StatusCode::CREATED);
    let uid: Option<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM support_requests WHERE id = $1")
            .bind(Uuid::parse_str(v["id"].as_str().unwrap()).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(uid, None);

    // Email 格式錯、帶 wishlist_id（未知欄位）→ 422
    let (st, _, _) = create_public(&pool, "10.2.0.4", ok("not-an-email")).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let mut b = ok("x@example.com");
    b["wishlist_id"] = json!(Uuid::new_v4());
    let (st, _, _) = create_public(&pool, "10.2.0.4", b).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // 同 Email 同時 open ≤ 3（不分大小寫）
    for i in 0..2 {
        let (st, _, _) =
            create_public(&pool, &format!("10.3.0.{i}"), ok("NOBODY@example.com")).await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (st, _, v) = create_public(&pool, "10.3.0.9", ok("nobody@example.com")).await;
    assert_eq!(
        (st, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("SUPPORT_OPEN_LIMIT"))
    );

    // 每 IP 限流
    for i in 0..30 {
        let (st, _, _) = create_public(&pool, "10.4.0.1", ok(&format!("ip{i}@example.com"))).await;
        assert_eq!(st, StatusCode::CREATED);
    }
    let (st, _, _) = create_public(&pool, "10.4.0.1", ok("ip9@example.com")).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn check_constraint_deletion_and_retention(pool: PgPool) {
    let a = user(&pool, "a").await;
    for (uid, email) in [(None, None), (Some(a.id), Some("x@example.com"))] {
        let r = sqlx::query("INSERT INTO support_requests (user_id, contact_email, category, body) VALUES ($1, $2, 'other', 'x')")
            .bind(uid).bind(email).execute(&pool).await;
        assert!(r.is_err(), "exactly one requester must be present");
    }

    // 保留期：closed 且處理超過 365 天者刪除；open 與較新的保留
    let ins = |status: &'static str, days: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>("INSERT INTO support_requests (contact_email, category, body, status, handled_at)
                VALUES ('r@example.com', 'other', 'x', $1, CASE WHEN $1 = 'closed' THEN now() - make_interval(days => $2) END) RETURNING id")
                .bind(status).bind(days).fetch_one(&pool).await.unwrap()
        }
    };
    let old = ins("closed", 400).await;
    let recent = ins("closed", 30).await;
    let open = ins("open", 0).await;
    sqlx::query(
        "UPDATE support_requests SET created_at = now() - interval '800 days' WHERE id = $1",
    )
    .bind(open)
    .execute(&pool)
    .await
    .unwrap();
    wishly_api::ratelimit::cleanup(&pool).await.unwrap();
    let left: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM support_requests WHERE contact_email = 'r@example.com'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(!left.contains(&old) && left.contains(&recent) && left.contains(&open));

    // 帳號刪除清掉該使用者的工單
    create(&pool, &a.token, req("account", "刪帳號前")).await;
    let (st, _, _) = call(
        &pool,
        "DELETE",
        "/me",
        &ck(&a.token),
        Some(json!({"confirm": "DELETE"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM support_requests WHERE user_id = $1")
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn admin_list_status_all(pool: PgPool) {
    let a = user(&pool, "a").await;
    let admin = staff(&pool, "admin").await;
    let mut ids = vec![];
    for i in 0..3 {
        let (_, _, v) = create(&pool, &a.token, req("other", &format!("#{i}"))).await;
        ids.push(v["id"].as_str().unwrap().to_string());
    }
    // 中間那張結案
    let (st, _, _) = call(
        &pool,
        "PATCH",
        &format!("/admin/support-requests/{}", ids[1]),
        &ck(&admin.token),
        Some(json!({"reply":"ok"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let get = |path: String| {
        let pool = pool.clone();
        let tok = admin.token.clone();
        async move { call(&pool, "GET", &path, &ck(&tok), None).await }
    };
    // 新到舊、兩種狀態都有；limit=2 分頁，游標接續
    let (st, _, p1) = get("/admin/support-requests?status=all&limit=2".into()).await;
    assert_eq!(st, StatusCode::OK, "{p1}");
    let got: Vec<(&str, &str)> = p1["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["id"].as_str().unwrap(), r["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [(ids[2].as_str(), "open"), (ids[1].as_str(), "closed")]
    );
    let cur = p1["next_cursor"].as_str().expect("有下一頁").to_string();
    let (_, _, p2) = get(format!(
        "/admin/support-requests?status=all&limit=2&cursor={cur}"
    ))
    .await;
    let rest: Vec<&str> = p2["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(rest, [ids[0].as_str()]);
    assert!(p2["next_cursor"].is_null());
    // 省略仍是 open（由舊到新）；無效值 422
    let (_, _, d) = get("/admin/support-requests".into()).await;
    let open: Vec<&str> = d["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(open, [ids[0].as_str(), ids[2].as_str()]);
    let (st, _, _) = get("/admin/support-requests?status=ALL".into()).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
}

/// 某人的 support.new 筆數
async fn support_new(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE kind = 'support.new' AND user_id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn new_request_notifies_support_staff_once_until_read(pool: PgPool) {
    let a = user(&pool, "a").await;
    let admin = staff(&pool, "admin").await;
    let sup = staff(&pool, "sup").await;
    let fin = staff(&pool, "fin").await;
    let gone = staff(&pool, "gone").await;
    set_roles(&pool, sup.id, &["support"]).await;
    set_roles(&pool, fin.id, &["finance"]).await;
    set_roles(&pool, gone.id, &["support"]).await;
    sqlx::query("UPDATE users SET blocked_at = now() WHERE id = $1")
        .bind(gone.id)
        .execute(&pool)
        .await
        .unwrap();

    let (st, _, _) = create(&pool, &a.token, req("account", "祕密內文")).await;
    assert_eq!(st, StatusCode::CREATED);
    for (u, n) in [
        (admin.id, 1),
        (sup.id, 1),
        (fin.id, 0),
        (gone.id, 0),
        (a.id, 0),
    ] {
        assert_eq!(support_new(&pool, u).await, n, "{u}");
    }
    // 未登入工單：上一則還在 outbox（尚未寫站內）也算未讀，不重複
    let (st, _, _) = create_public(
        &pool,
        "10.5.0.1",
        json!({"email":"guest@example.com","category":"other","body":"訪客內文"}),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(support_new(&pool, sup.id).await, 1);
    // 進站內後仍未讀：不重複
    wishly_api::notify::tick_at(&pool, common::noon())
        .await
        .unwrap();
    let (inbox, link): (bool, Option<String>) = sqlx::query_as(
        "SELECT inbox_at IS NOT NULL, inbox_link FROM notifications WHERE kind = 'support.new' AND user_id = $1")
        .bind(sup.id).fetch_one(&pool).await.unwrap();
    assert_eq!((inbox, link.as_deref()), (true, Some("/admin/support")));
    create(&pool, &a.token, req("other", "第二筆")).await;
    assert_eq!(support_new(&pool, sup.id).await, 1);
    // support 讀過後，下一張工單會再通知他；admin 還沒讀，不再新增
    let (st, _, _) = call(
        &pool,
        "POST",
        "/me/notifications/read-all",
        &ck(&sup.token),
        None,
    )
    .await;
    assert!(st.is_success(), "{st}");
    let (st, _, _) = create_public(
        &pool,
        "10.5.0.2",
        json!({"email":"g2@example.com","category":"other","body":"x"}),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(support_new(&pool, sup.id).await, 2);
    assert_eq!(support_new(&pool, admin.id).await, 1);

    // payload 不含內文、Email、提出者
    let payloads: Vec<String> =
        sqlx::query_scalar("SELECT payload::text FROM notifications WHERE kind = 'support.new'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(payloads.iter().all(|p| p == "{}"), "{payloads:?}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn admin_list_context(pool: PgPool) {
    let a = user(&pool, "a").await;
    let fin = staff(&pool, "fin").await;
    set_roles(&pool, fin.id, &["finance"]).await;
    let wl = wishlist(&pool, a.id, ListOpts::default()).await;
    let tp = topup_credit(&pool, a.id, 100).await;
    let (st, _, t1) = create(
        &pool,
        &a.token,
        Some(json!({"category":"wishlist","body":"x","wishlist_id": wl.id, "topup_id": tp})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "{t1}");
    let (_, _, t2) = create(&pool, &a.token, req("account", "y")).await;
    // 送出後才被停權、錢包凍結、清單下架
    sqlx::query("UPDATE users SET blocked_at = now() WHERE id = $1")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE point_wallets SET status = 'frozen' WHERE user_id = $1")
        .bind(a.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE wishlists SET moderation_status = 'hidden', moderation_reason = 'x' WHERE id = $1",
    )
    .bind(wl.id)
    .execute(&pool)
    .await
    .unwrap();
    let (st, _, v) = call(
        &pool,
        "GET",
        "/admin/support-requests",
        &ck(&fin.token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v["data"].as_array().unwrap();
    let r1 = rows.iter().find(|r| r["id"] == t1["id"]).unwrap();
    assert_eq!(r1["user"]["blocked"], true);
    assert_eq!(r1["user"]["wallet"]["status"], "frozen");
    assert_eq!(r1["wishlist"]["id"], json!(wl.id));
    assert_eq!(r1["wishlist"]["slug"].as_str(), Some(wl.slug.as_str()));
    assert_eq!(r1["wishlist"]["moderation_status"], "hidden");
    assert!(r1["wishlist"]["title"].is_string());
    let trade: String = sqlx::query_scalar("SELECT merchant_trade_no FROM topups WHERE id = $1")
        .bind(tp)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(r1["topup"]["merchant_trade_no"], json!(trade));
    assert_eq!(r1["topup"]["user_id"], json!(a.id));
    assert_eq!(r1["topup"]["status"], "paid");
    let r2 = rows.iter().find(|r| r["id"] == t2["id"]).unwrap();
    assert!(r2["wishlist"].is_null() && r2["topup"].is_null());
    assert_eq!(r2["user"]["blocked"], true);
    // 仍不含會員 Email
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!v.to_string().contains(&email));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn member_conversation_attachment_and_close(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let stranger = user(&pool, "stranger").await;
    let agent = staff(&pool, "agent").await;
    let finance = staff(&pool, "finance").await;
    set_roles(&pool, agent.id, &["support"]).await;
    set_roles(&pool, finance.id, &["finance"]).await;
    let (st, _, ticket) = create(&pool, &owner.token, req("wallet", "初始內容")).await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, _, second) = create(&pool, &owner.token, req("other", "第二張")).await;
    let id = ticket["id"].as_str().unwrap();
    let member = format!("/me/support-requests/{id}/messages");
    let case = format!("/admin/support-requests/{id}");
    let admin = format!("{case}/messages");
    let app = test_app(&pool);
    let owner_headers = ck(&owner.token);
    let agent_headers = ck(&agent.token);
    let stranger_headers = ck(&stranger.token);
    let finance_headers = ck(&finance.token);
    let text = Some(json!({"body": "請補充時間"}));
    for (method, route, headers, body, expected) in [
        (
            "GET",
            &member,
            &stranger_headers,
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            "POST",
            &member,
            &stranger_headers,
            text.clone(),
            StatusCode::NOT_FOUND,
        ),
        ("GET", &admin, &owner_headers, None, StatusCode::FORBIDDEN),
        (
            "POST",
            &admin,
            &finance_headers,
            text.clone(),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            call_app(&app, method, route, headers, body).await.0,
            expected
        );
    }
    let (st, _, v) = call_app(&app, "POST", &admin, &agent_headers, text.clone()).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    let payloads: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM notifications WHERE kind = 'support.replied' AND user_id = $1",
    )
    .bind(owner.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(payloads, [json!({})]);
    wishly_api::notify::tick_at(&pool, common::noon())
        .await
        .unwrap();
    let (st, _, _) = call_app(
        &app,
        "POST",
        "/me/notifications/read-all",
        &agent_headers,
        None,
    )
    .await;
    assert!(st.is_success());

    let attachment = json!({"name":"receipt.png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="});
    let response = Some(json!({"body":"昨天","attachment":attachment}));
    let (st, _, v) = call_app(&app, "POST", &member, &owner_headers, response).await;
    assert_eq!(st, StatusCode::CREATED, "{v}");
    assert_eq!(support_new(&pool, agent.id).await, 2);

    let (st, _, timeline) = call_app(&app, "GET", &member, &owner_headers, None).await;
    assert_eq!(st, StatusCode::OK);
    let rows = timeline["data"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, (side, body, attached)) in rows
        .iter()
        .zip([("staff", "請補充時間", false), ("requester", "昨天", true)])
    {
        assert_eq!(row["side"], side);
        assert_eq!(row["body"], body);
        assert_eq!(row["attachment"], attached);
        assert!(row["created_at"].is_string());
        assert!(row.get("assignee_id").is_none() && row.get("author_id").is_none());
    }
    let (st, _, staff_view) = call_app(&app, "GET", &admin, &finance_headers, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(staff_view["data"].as_array().unwrap().len(), 2);
    let message = rows[1]["id"].as_str().unwrap();
    let encrypted: Vec<u8> =
        sqlx::query_scalar("SELECT attachment_data FROM support_messages WHERE id=$1")
            .bind(Uuid::parse_str(message).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    let plaintext = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        attachment["data"].as_str().unwrap(),
    )
    .unwrap();
    assert!(!encrypted
        .windows(plaintext.len())
        .any(|part| part == plaintext));
    let file = format!("{member}/{message}/attachment");
    for (path, headers) in [
        (&file, &owner_headers),
        (&format!("{admin}/{message}/attachment"), &finance_headers),
    ] {
        let (st, _, download) = call_app(&app, "GET", path, headers, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(download["name"], attachment["name"]);
        assert_eq!(download["data"], attachment["data"]);
    }
    let other_id = second["id"].as_str().unwrap();
    for (path, headers) in [
        (file.clone(), &stranger_headers),
        (file.replace(id, other_id), &owner_headers),
        (
            format!("/admin/support-requests/{other_id}/messages/{message}/attachment"),
            &agent_headers,
        ),
    ] {
        assert_eq!(
            call_app(&app, "GET", &path, headers, None).await.0,
            StatusCode::NOT_FOUND
        );
    }
    let (st, _, _) = call_app(
        &app,
        "PATCH",
        &case,
        &agent_headers,
        Some(json!({"reply":"已處理"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    for (path, headers) in [(&member, &owner_headers), (&admin, &agent_headers)] {
        assert_eq!(
            call_app(&app, "POST", path, headers, text.clone()).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            call_app(&app, "GET", path, headers, None).await.2["data"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn attachment_size_boundary_and_invalid_content(pool: PgPool) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let owner = user(&pool, "owner").await;
    let (_, _, ticket) = create(&pool, &owner.token, req("other", "附件")).await;
    let path = format!(
        "/me/support-requests/{}/messages",
        ticket["id"].as_str().unwrap()
    );
    let mut oversized = b"%PDF-1.7\n".to_vec();
    oversized.resize(1024 * 1024 + 1, b' ');
    let app = test_app(&pool);
    for attachment in [
        json!({"name": "note.pdf", "data": "!"}),
        json!({"name": "note.png", "data": STANDARD.encode("plaintext")}),
        json!({"name": "large.pdf", "data": STANDARD.encode(&oversized)}),
    ] {
        let (st, _, _) = call_app(
            &app,
            "POST",
            &path,
            &ck(&owner.token),
            Some(json!({"body":"檔案","attachment":attachment})),
        )
        .await;
        assert!(
            matches!(
                st,
                StatusCode::UNPROCESSABLE_ENTITY | StatusCode::PAYLOAD_TOO_LARGE
            ),
            "{st}"
        );
    }
    let (st, _, v) = call_app(&app, "GET", &path, &ck(&owner.token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(v["data"], json!([]));
    oversized.pop();
    let data = STANDARD.encode(oversized);
    let (status, _, message) = call_app(
        &app,
        "POST",
        &path,
        &ck(&owner.token),
        Some(json!({"body":"剛好 1 MiB","attachment":{"name":"limit.pdf","data":data}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{message}");
    let download = format!("{path}/{}/attachment", message["id"].as_str().unwrap());
    let (status, _, file) = call_app(&app, "GET", &download, &ck(&owner.token), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        file["data"].as_str() == Some(data.as_str()),
        "download must match the original attachment"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn assignment_requires_support_and_an_active_eligible_assignee(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let admin = staff(&pool, "admin").await;
    let support = staff(&pool, "support").await;
    let finance = staff(&pool, "finance").await;
    let blocked = staff(&pool, "blocked").await;
    set_roles(&pool, support.id, &["support"]).await;
    set_roles(&pool, finance.id, &["finance"]).await;
    sqlx::query("UPDATE users SET blocked_at = now() WHERE id = $1")
        .bind(blocked.id)
        .execute(&pool)
        .await
        .unwrap();
    let (_, _, ticket) = create(&pool, &owner.token, req("other", "指派")).await;
    let app = test_app(&pool);
    let headers = ck(&support.token);
    let path = format!(
        "/admin/support-requests/{}/assignment",
        ticket["id"].as_str().unwrap()
    );
    let (st, _, choices) = call_app(
        &app,
        "GET",
        "/admin/support-requests/assignees",
        &headers,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let choices = choices["data"].as_array().unwrap();
    assert_eq!(choices.len(), 2);
    for (id, name) in [(admin.id, "admin"), (support.id, "support")] {
        assert!(choices
            .iter()
            .any(|r| r["id"] == json!(id) && r["display_name"] == name));
    }
    let assignment = |id: Option<Uuid>| Some(json!({"assignee_id":id}));
    let (st, _, _) = call_app(
        &app,
        "PATCH",
        &path,
        &ck(&finance.token),
        assignment(Some(admin.id)),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    for id in [finance.id, owner.id, blocked.id, Uuid::new_v4()] {
        let (st, _, _) = call_app(&app, "PATCH", &path, &headers, assignment(Some(id))).await;
        assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    }
    for assignee in [Some(admin.id), Some(support.id), None] {
        let (st, _, row) = call_app(&app, "PATCH", &path, &headers, assignment(assignee)).await;
        assert_eq!(st, StatusCode::OK, "{row}");
        assert_eq!(row.get("assignee_id"), Some(&json!(assignee)));
        let (st, _, list) = call_app(&app, "GET", "/admin/support-requests", &headers, None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(list["data"][0].get("assignee_id"), Some(&json!(assignee)));
    }
    let (st, _, list) =
        call_app(&app, "GET", "/me/support-requests", &ck(&owner.token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(list["data"][0].get("assignee_id").is_none());
    for change in [
        "UPDATE users SET staff_roles = '{finance}' WHERE id = $1",
        "UPDATE users SET blocked_at = now() WHERE id = $1",
        "UPDATE users SET deleted_at = now(), display_name = '已刪除' WHERE id = $1",
    ] {
        sqlx::query(
            "UPDATE users SET staff_roles = '{admin,support}', blocked_at = NULL WHERE id = $1",
        )
        .bind(admin.id)
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            call_app(&app, "PATCH", &path, &headers, assignment(Some(admin.id)))
                .await
                .0,
            StatusCode::OK
        );
        set_roles(&pool, admin.id, &["admin"]).await;
        let list = call_app(&app, "GET", "/admin/support-requests", &headers, None)
            .await
            .2;
        assert_eq!(list["data"][0]["assignee_id"], json!(admin.id));
        sqlx::query(change)
            .bind(admin.id)
            .execute(&pool)
            .await
            .unwrap();
        let list = call_app(&app, "GET", "/admin/support-requests", &headers, None)
            .await
            .2;
        assert_eq!(list["data"][0]["assignee_id"], Value::Null);
        assert_eq!(list["data"][0]["assignee_name"], Value::Null);
    }
    let ticket_path = path.strip_suffix("/assignment").unwrap();
    assert_eq!(
        call_app(
            &app,
            "PATCH",
            ticket_path,
            &headers,
            Some(json!({"reply":"完成"}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call_app(&app, "PATCH", &path, &headers, assignment(Some(support.id)))
            .await
            .0,
        StatusCode::CONFLICT
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn concurrent_followups_respect_file_and_message_limits(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let (_, _, ticket) = create(&pool, &owner.token, req("other", "附件數量")).await;
    let id = Uuid::parse_str(ticket["id"].as_str().unwrap()).unwrap();
    let path = format!("/me/support-requests/{id}/messages");
    let headers = ck(&owner.token);
    let app = test_app(&pool);
    sqlx::query("INSERT INTO support_messages(request_id,side,body,attachment_name,attachment_data)
        SELECT $1,'staff','x', CASE WHEN n <= 9 THEN 'a.png' END, CASE WHEN n <= 9 THEN $2::bytea END
        FROM generate_series(1,198) AS n")
        .bind(id).bind(wishly_api::sealed::seal(b"test")).execute(&pool).await.unwrap();
    let body = Some(json!({"body":"補充","attachment":{"name":"a.pdf","data":"JVBERi0xLjQK"}}));
    // 先握住工單列鎖，讓兩個請求確定重疊：沒有 FOR UPDATE 時兩者都會先數完再寫入
    let mut gate = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM support_requests WHERE id=$1 FOR UPDATE")
        .bind(id)
        .execute(&mut *gate)
        .await
        .unwrap();
    let release = async {
        wait_until("two follow-ups blocked on the ticket row", || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'")
                .fetch_one(&pool).await.unwrap() >= 2
        })
        .await;
        gate.commit().await.unwrap();
    };
    let (left, right, _) = tokio::join!(
        call_app(&app, "POST", &path, &headers, body.clone()),
        call_app(&app, "POST", &path, &headers, body),
        release,
    );
    let mut codes = [left.0, right.0];
    codes.sort();
    assert_eq!(
        codes,
        [StatusCode::CREATED, StatusCode::CONFLICT],
        "並行追問不可超過附件上限"
    );
    for expected in [StatusCode::CREATED, StatusCode::CONFLICT] {
        assert_eq!(
            call_app(
                &app,
                "POST",
                &path,
                &headers,
                Some(json!({"body":"無附件"}))
            )
            .await
            .0,
            expected
        );
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn guest_closing_reply_requires_explicit_sharing(pool: PgPool) {
    let agent = staff(&pool, "agent").await;
    for share in [None, Some(false), Some(true)] {
        let (st, _, ticket) = create_public(
            &pool,
            "10.2.4.1",
            json!({"email":"guest@example.com","category":"other","body":"提問"}),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
        let id = Uuid::parse_str(ticket["id"].as_str().unwrap()).unwrap();
        let mut closing = json!({"reply":"已處理"});
        if let Some(value) = share {
            closing["share_reply"] = json!(value);
        }
        let (st, _, reply) = call(
            &pool,
            "PATCH",
            &format!("/admin/support-requests/{id}"),
            &ck(&agent.token),
            Some(closing),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{reply}");
        let shared: bool =
            sqlx::query_scalar("SELECT reply_shared FROM support_requests WHERE id=$1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(shared, share.unwrap_or(false));
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn assignment_waits_on_ticket_lock_then_sees_close(pool: PgPool) {
    let owner = user(&pool, "owner").await;
    let agent = staff(&pool, "agent").await;
    let (_, _, ticket) = create(&pool, &owner.token, req("other", "指派與結案")).await;
    let id = Uuid::parse_str(ticket["id"].as_str().unwrap()).unwrap();
    let app = test_app(&pool);
    // 結案在另一個交易內先拿到工單列鎖；指派要等它提交後才看得到已結案
    let mut gate = pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE support_requests SET status='closed', reply='已處理', handled_at=now() WHERE id=$1",
    )
    .bind(id)
    .execute(&mut *gate)
    .await
    .unwrap();
    let release = async {
        wait_until("assignment blocked on the ticket row", || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND wait_event_type='Lock'")
                .fetch_one(&pool).await.unwrap() >= 1
        })
        .await;
        gate.commit().await.unwrap();
    };
    let (path, headers) = (
        format!("/admin/support-requests/{id}/assignment"),
        ck(&agent.token),
    );
    let (assigned, _) = tokio::join!(
        call_app(
            &app,
            "PATCH",
            &path,
            &headers,
            Some(json!({"assignee_id":agent.id})),
        ),
        release,
    );
    let assignee: Option<Uuid> =
        sqlx::query_scalar("SELECT assignee_id FROM support_requests WHERE id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        assigned.0 == StatusCode::CONFLICT && assignee.is_none(),
        "已結案的工單不可再指派: {} {assignee:?}",
        assigned.0
    );
}
