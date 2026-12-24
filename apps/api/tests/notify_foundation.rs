//! 通知基礎設施：worker 順序（安靜時段 / 驚喜把關 / 合併 / 偏好 / 退避）、站內通知 API、requeue、退訂與偏好。
//! 寄信一律指向不存在的 SMTP 埠：能寄成功的路徑由 smtp_worker.rs 覆蓋，這裡要驗的是「寄不出去」與「根本不寄」。
mod common;
use axum::http::StatusCode;
use chrono::{TimeZone, Utc};
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;
use wishly_api::notify;

// 全域 config 先搶先贏：每個測試都要先呼叫，否則會寄到 Mailpit
fn init() {
    let mut c = wishly_api::config::Config::dev();
    c.cf_account_id = None;
    c.cf_email_api_token = None;
    c.smtp_port = 1;
    wishly_api::config::init(c);
}

/// birthday.nudge 是 Social 類、不需額外資料列的樣本；寄前重驗要求生日已公開
async fn push_social(pool: &PgPool, uid: Uuid) -> Uuid {
    sqlx::query(
        "UPDATE users SET birthday='10-05', birthday_visibility='friends'::share_level WHERE id=$1",
    )
    .bind(uid)
    .execute(pool)
    .await
    .unwrap();
    push(pool, uid, "birthday.nudge", json!({"birthday": "10-05"})).await
}

async fn push(pool: &PgPool, uid: Uuid, kind: &str, payload: Value) -> Uuid {
    // 建立時間往前推，避開認領確認 email 的 10 分鐘合併窗口
    sqlx::query_scalar("INSERT INTO notifications (user_id, channel, kind, payload, created_at) VALUES ($1,'email',$2,$3, now() - interval '11 minutes') RETURNING id")
        .bind(uid).bind(kind).bind(payload).fetch_one(pool).await.unwrap()
}

type Row = (String, Option<String>, i16, bool, Option<String>);
async fn row(pool: &PgPool, id: Uuid) -> Row {
    sqlx::query_as("SELECT status::text, last_error, attempts, inbox_at IS NOT NULL, inbox_title FROM notifications WHERE id=$1")
        .bind(id).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn quiet_hours_defer_email_not_inbox(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let wl = wishlist(&pool, u.id, ListOpts::default()).await;
    let gifts = push(
        &pool,
        u.id,
        "owner.delivered",
        json!({"wishlist_id": wl.id}),
    )
    .await;
    let social = push_social(&pool, u.id).await;
    let closing = push(
        &pool,
        u.id,
        "wishlist.closing",
        json!({"wishlist_id": wl.id}),
    )
    .await;
    let account = push(&pool, u.id, "wallet.unfrozen", json!({})).await;
    let paused = push(&pool, u.id, "site.paused", json!({"wishlist_id": wl.id})).await;
    // 台北 23:00（UTC 15:00）
    let now = Utc.with_ymd_and_hms(2026, 10, 31, 15, 0, 0).unwrap();
    notify::tick_at(&pool, now).await.unwrap();
    for id in [gifts, social] {
        let (st, _, attempts, inbox, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), attempts, inbox),
            ("pending", 0, true),
            "站內立即寫入，email 延後且不算嘗試"
        );
    }
    let at: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT scheduled_at FROM notifications WHERE id=$1")
            .bind(gifts)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        at,
        Utc.with_ymd_and_hms(2026, 11, 1, 1, 0, 0).unwrap(),
        "延到下一個台北 09:00"
    );
    // Account 不延後（寄不出去所以留在 pending，但已嘗試並寫入站內信）
    for id in [closing, account, paused] {
        let (_, _, attempts, inbox, _) = row(&pool, id).await;
        assert_eq!((attempts, inbox), (1, true));
    }
    // 第二輪（09:00）：站內欄位凍結，不重寫（標題改成哨兵值，若被覆寫就會變回去）
    sqlx::query("UPDATE notifications SET inbox_title='frozen', scheduled_at=now() WHERE id=$1")
        .bind(gifts)
        .execute(&pool)
        .await
        .unwrap();
    let at0: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT inbox_at FROM notifications WHERE id=$1")
            .bind(gifts)
            .fetch_one(&pool)
            .await
            .unwrap();
    notify::tick_at(&pool, Utc.with_ymd_and_hms(2026, 11, 1, 1, 0, 0).unwrap())
        .await
        .unwrap();
    let (st, _, attempts, _, title) = row(&pool, gifts).await;
    assert_eq!(
        (st.as_str(), attempts, title.as_deref()),
        ("pending", 1, Some("frozen"))
    );
    let at1: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT inbox_at FROM notifications WHERE id=$1")
            .bind(gifts)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(at0, at1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn night_rows_each_get_inbox_then_bundle_email(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let u = user(&pool, "u").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let mut ids = vec![];
    for t in ["甲", "乙"] {
        let it = item(&pool, wl.id, t, 1).await;
        ids.push(
            push(
                &pool,
                u.id,
                "claim.expired",
                json!({"wishlist_id": wl.id, "item_id": it}),
            )
            .await,
        );
    }
    notify::tick_at(&pool, Utc.with_ymd_and_hms(2026, 10, 31, 15, 0, 0).unwrap())
        .await
        .unwrap();
    for id in &ids {
        let (st, _, _, inbox, _) = row(&pool, *id).await;
        assert_eq!(
            (st.as_str(), inbox),
            ("pending", true),
            "第一輪各自進站內，不互相合併"
        );
    }
    sqlx::query("UPDATE notifications SET scheduled_at = now() WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&pool)
        .await
        .unwrap();
    notify::tick_at(&pool, Utc.with_ymd_and_hms(2026, 11, 1, 1, 0, 0).unwrap())
        .await
        .unwrap();
    let mut bundled = 0;
    for id in &ids {
        let (st, err, _, inbox, _) = row(&pool, *id).await;
        assert!(inbox, "兩筆站內都保留");
        bundled +=
            (st == "sent" && err.as_deref().is_some_and(|e| e.starts_with("bundled:"))) as i32;
    }
    assert_eq!(bundled, 1, "email 合成一封");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn inbox_pref_off_skips_inbox_but_still_emails(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    sqlx::query("UPDATE users SET notification_prefs='{\"inbox_social\": false, \"inbox_gifts\": false}' WHERE id=$1").bind(u.id).execute(&pool).await.unwrap();
    let social = push_social(&pool, u.id).await;
    let gifts = push(&pool, u.id, "owner.delivered", json!({})).await;
    let account = push(&pool, u.id, "site.paused", json!({})).await;
    notify::tick_at(&pool, noon()).await.unwrap();
    for (id, inbox) in [(social, false), (gifts, false), (account, true)] {
        let (st, _, attempts, has, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), attempts, has),
            ("pending", 1, inbox),
            "email 照常嘗試寄出"
        );
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn smtp_failure_does_not_block_batch_inbox(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let ids = [
        push(&pool, u.id, "wallet.frozen", json!({})).await,
        push(&pool, u.id, "wallet.unfrozen", json!({})).await,
        push(&pool, u.id, "funding.expired", json!({})).await,
    ];
    notify::tick_at(&pool, noon()).await.unwrap();
    for id in ids {
        let (st, err, attempts, inbox, _) = row(&pool, id).await;
        assert!(
            inbox && st == "pending" && attempts == 1 && err.is_some(),
            "寄信失敗但站內已寫入"
        );
    }
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn birthday_friend_reaches_inbox_when_email_social_off(pool: PgPool) {
    init();
    let o = user(&pool, "壽星").await;
    let f = user(&pool, "友").await;
    befriend(&pool, o.id, f.id).await;
    sqlx::query(
        "UPDATE users SET birthday='10-05', birthday_visibility='friends'::share_level WHERE id=$1",
    )
    .bind(o.id)
    .execute(&pool)
    .await
    .unwrap();
    wishlist(&pool, o.id, ListOpts::default()).await;
    sqlx::query("UPDATE wishlists SET birthday_notify=true WHERE owner_id=$1")
        .bind(o.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE users SET notification_prefs='{\"email_social\": false}' WHERE id=$1")
        .bind(f.id)
        .execute(&pool)
        .await
        .unwrap();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 28).unwrap();
    assert_eq!(
        wishly_api::birthday::birthday_tick_at(&pool, day)
            .await
            .unwrap(),
        1
    );
    notify::tick_at(&pool, noon()).await.unwrap();
    let (st, err, _, inbox, _) = sqlx::query_as::<_, Row>("SELECT status::text, last_error, attempts, inbox_at IS NOT NULL, inbox_title FROM notifications WHERE kind='birthday.friend'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(
        (st.as_str(), err.as_deref(), inbox),
        ("cancelled", Some("muted"), true)
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn surprise_lock_cancels_owner_side_kinds(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let locked = wishlist(
        &pool,
        u.id,
        ListOpts {
            surprise: true,
            event_offset_days: Some(30),
            ..Default::default()
        },
    )
    .await;
    let open = wishlist(&pool, u.id, ListOpts::default()).await;
    let it = item(&pool, locked.id, "禮物", 1).await;
    let mut ids = vec![];
    for k in [
        "owner.funded",
        "owner.shipped",
        "claim.cancelled_by_donor",
        "item.reopened",
        "event.summary",
    ] {
        ids.push(
            push(
                &pool,
                u.id,
                k,
                json!({"wishlist_id": locked.id, "item_id": it, "givers": 2}),
            )
            .await,
        );
    }
    notify::tick_at(&pool, noon()).await.unwrap();
    for id in ids {
        let (st, err, _, inbox, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), err.as_deref(), inbox),
            ("cancelled", Some("surprise locked"), false)
        );
    }
    // 未鎖定的清單照常處理（進站內信）；wishlist.moderated 不在把關名單，鎖定中也送達
    let ok = push(&pool, u.id, "owner.funded", json!({"wishlist_id": open.id})).await;
    let moderated = push(
        &pool,
        u.id,
        "wishlist.moderated",
        json!({"wishlist_id": locked.id, "hidden": true, "reason": "x"}),
    )
    .await;
    notify::tick_at(&pool, noon()).await.unwrap();
    assert!(row(&pool, ok).await.3 && row(&pool, moderated).await.3);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn bundles_same_kind_into_one_mail(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let u = user(&pool, "u").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let mut ids = vec![];
    for t in ["甲", "乙", "丙"] {
        let it = item(&pool, wl.id, t, 1).await;
        ids.push(
            push(
                &pool,
                u.id,
                "claim.expired",
                json!({"wishlist_id": wl.id, "item_id": it}),
            )
            .await,
        );
    }
    // 另一位收件人不受影響
    let other = push(
        &pool,
        owner.id,
        "claim.expired",
        json!({"wishlist_id": wl.id}),
    )
    .await;
    notify::tick_at(&pool, noon()).await.unwrap();
    let mut main = 0;
    let mut bundled = 0;
    for id in &ids {
        let (st, err, _, inbox, title) = row(&pool, *id).await;
        if st == "sent" && err.as_deref().is_some_and(|e| e.starts_with("bundled:")) {
            bundled += 1;
            assert!(!inbox);
        } else {
            main += 1;
            assert!(inbox && title.unwrap().ends_with("（共 3 件）"));
        }
    }
    assert_eq!((main, bundled), (1, 2));
    assert!(row(&pool, other).await.3);
    // 內文列出其餘品項
    let (_, body) = notify::render_lang(
        notify::Lang::Zh,
        "claim.expired",
        "清單",
        &json!({"item_title": "甲", "more_items": ["乙", "丙"]}),
    );
    assert!(body.contains("- 乙") && body.contains("- 丙"));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn stale_confirmation_is_cancelled_and_not_bundled(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 5).await;
    let (_, live) = user_claim(&pool, it, 1).await;
    let (_, gone) = user_claim(&pool, it, 1).await;
    sqlx::query("UPDATE claims SET status='cancelled' WHERE id=$1")
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap(); // 認領自動排的確認信，這裡只驗手動塞的兩筆
    let uid: Uuid = sqlx::query_scalar("SELECT user_id FROM claims WHERE id=$1")
        .bind(live)
        .fetch_one(&pool)
        .await
        .unwrap();
    let a = push(
        &pool,
        uid,
        "claim.confirmation",
        json!({"wishlist_id": wl.id, "item_id": it, "claim_id": live}),
    )
    .await;
    let b = push(
        &pool,
        uid,
        "claim.confirmation",
        json!({"wishlist_id": wl.id, "item_id": it, "claim_id": gone}),
    )
    .await;
    notify::tick_at(&pool, noon()).await.unwrap();
    assert_eq!(
        row(&pool, b).await.1.as_deref(),
        Some("claim no longer active")
    );
    assert_eq!(row(&pool, a).await.2, 1);
    assert!(sqlx::query_scalar::<_, Option<String>>(
        "SELECT payload->>'more_items' FROM notifications WHERE id=$1"
    )
    .bind(a)
    .fetch_one(&pool)
    .await
    .unwrap()
    .is_none());
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn failed_send_backs_off_then_fails(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let id = push(&pool, u.id, "wallet.unfrozen", json!({})).await;
    notify::tick(&pool).await.unwrap();
    let (st, err, attempts, ..) = row(&pool, id).await;
    assert_eq!((st.as_str(), attempts), ("pending", 1));
    assert!(err.is_some());
    let secs: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM scheduled_at - now())::float8 FROM notifications WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        (50.0..=61.0).contains(&secs),
        "第一次退避 1 分鐘，實際 {secs}"
    );
    // 領取租約：還沒到期不會被撿起
    assert_eq!(notify::tick(&pool).await.unwrap(), 0);
    // 第 6 次仍失敗 -> failed
    sqlx::query("UPDATE notifications SET attempts = 5, scheduled_at = now() WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    notify::tick(&pool).await.unwrap();
    let (st, _, attempts, ..) = row(&pool, id).await;
    assert_eq!((st.as_str(), attempts), ("failed", 6));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn muted_and_emailless_users_still_get_inbox(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let wl = wishlist(&pool, u.id, ListOpts::default()).await;
    sqlx::query("UPDATE users SET notification_prefs='{\"email_gifts\": false, \"email_social\": false}' WHERE id=$1").bind(u.id).execute(&pool).await.unwrap();
    let gifts = push(
        &pool,
        u.id,
        "owner.delivered",
        json!({"wishlist_id": wl.id}),
    )
    .await;
    let social = push_social(&pool, u.id).await;
    let account = push(&pool, u.id, "wallet.frozen", json!({})).await;
    notify::tick_at(&pool, noon()).await.unwrap();
    for id in [gifts, social] {
        let (st, err, _, inbox, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), err.as_deref(), inbox),
            ("cancelled", Some("muted"), true)
        );
    }
    let (st, _, _, inbox, _) = row(&pool, account).await;
    assert_eq!(
        (st.as_str(), inbox),
        ("pending", true),
        "Account 不可關閉：照常嘗試寄送"
    );
    // 沒有 email 的使用者
    let n = user(&pool, "n").await;
    sqlx::query("UPDATE users SET email=NULL WHERE id=$1")
        .bind(n.id)
        .execute(&pool)
        .await
        .unwrap();
    let id = push(&pool, n.id, "site.paused", json!({"wishlist_id": wl.id})).await;
    notify::tick_at(&pool, noon()).await.unwrap();
    let (st, err, _, inbox, _) = row(&pool, id).await;
    assert_eq!(
        (st.as_str(), err.as_deref(), inbox),
        ("cancelled", Some("no email recipient"), true)
    );
    let link: String = sqlx::query_scalar("SELECT inbox_link FROM notifications WHERE id=$1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(link, "/me/claims");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn inbox_api_is_scoped_to_caller(pool: PgPool) {
    init();
    let a = user(&pool, "a").await;
    let b = user(&pool, "b").await;
    let mut a_ids = vec![];
    for i in 0..5 {
        let id = push(&pool, a.id, "wallet.frozen", json!({})).await;
        sqlx::query("UPDATE notifications SET inbox_at = now() - make_interval(mins => $2), inbox_title = $3, inbox_link = '/me/wallet', inbox_body = 'b', inbox_category = 'account' WHERE id=$1")
            .bind(id).bind(i).bind(format!("t{i}")).execute(&pool).await.unwrap();
        a_ids.push(id);
    }
    let bid = push(&pool, b.id, "wallet.frozen", json!({})).await;
    sqlx::query("UPDATE notifications SET inbox_at = now(), inbox_title = 'b-only' WHERE id=$1")
        .bind(bid)
        .execute(&pool)
        .await
        .unwrap();
    push(&pool, a.id, "wallet.frozen", json!({})).await; // 未進站內信
    let (s, _, v) = call(
        &pool,
        "GET",
        "/me/notifications?limit=2",
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["unread"], 5);
    let titles: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["t0", "t1"]);
    assert_eq!(
        (&v["items"][0]["body"], &v["items"][0]["category"]),
        (&json!("b"), &json!("account"))
    );
    let (_, _, f) = call(
        &pool,
        "GET",
        "/me/notifications?category=gifts",
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(f["items"].as_array().unwrap().len(), 0);
    let (_, _, f) = call(
        &pool,
        "GET",
        "/me/notifications?category=account",
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(f["items"].as_array().unwrap().len(), 5);
    assert_eq!(
        call(
            &pool,
            "GET",
            "/me/notifications?category=nope",
            &ck(&a.token),
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let cursor = v["next_cursor"].as_str().unwrap().to_string();
    let (_, _, v2) = call(
        &pool,
        "GET",
        &format!("/me/notifications?limit=10&before={cursor}"),
        &ck(&a.token),
        None,
    )
    .await;
    let titles: Vec<&str> = v2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        (titles, v2["next_cursor"].is_null()),
        (vec!["t2", "t3", "t4"], true)
    );
    assert_eq!(
        call(
            &pool,
            "GET",
            "/me/notifications?limit=0",
            &ck(&a.token),
            None
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        call(&pool, "GET", "/me/notifications", &[], None).await.0,
        StatusCode::UNAUTHORIZED
    );
    // 非本人 404；本人標已讀
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("/me/notifications/{bid}/read"),
            &ck(&a.token),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &pool,
            "POST",
            &format!("/me/notifications/{}/read", a_ids[0]),
            &ck(&a.token),
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, _, c) = call(
        &pool,
        "GET",
        "/me/notifications/unread-count",
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(c["unread"], 4);
    assert_eq!(
        call(
            &pool,
            "POST",
            "/me/notifications/read-all",
            &ck(&a.token),
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, _, c) = call(
        &pool,
        "GET",
        "/me/notifications/unread-count",
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(c["unread"], 0);
    let (_, _, cb) = call(
        &pool,
        "GET",
        "/me/notifications/unread-count",
        &ck(&b.token),
        None,
    )
    .await;
    assert_eq!(cb["unread"], 1, "read-all 不影響他人");
    // 匯出含站內通知標題
    let (_, _, ex) = call(&pool, "GET", "/me/export", &ck(&a.token), None).await;
    assert_eq!(ex["notifications"].as_array().unwrap().len(), 5);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn account_deletion_clears_inbox(pool: PgPool) {
    init();
    let _cdn = common::cdn::init();
    let a = user(&pool, "a").await;
    let id = push(&pool, a.id, "wallet.frozen", json!({})).await;
    sqlx::query("UPDATE notifications SET inbox_at = now(), inbox_title = 'x', inbox_link = '/y', inbox_body = 'z', inbox_category = 'gifts' WHERE id=$1").bind(id).execute(&pool).await.unwrap();
    let (s, ..) = call(
        &pool,
        "DELETE",
        "/me",
        &ck(&a.token),
        Some(json!({"confirm": "DELETE"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let r: (bool, Option<String>, Option<String>, Option<String>, Option<String>) = sqlx::query_as("SELECT inbox_at IS NULL, inbox_title, inbox_link, inbox_body, inbox_category FROM notifications WHERE id=$1").bind(id).fetch_one(&pool).await.unwrap();
    assert_eq!(r, (true, None, None, None, None));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn requeue_only_recent_non_address_failures(pool: PgPool) {
    init();
    let st = staff(&pool, "s").await;
    let u = user(&pool, "u").await;
    let mk = |err: &'static str, age: &'static str| {
        let pool = pool.clone();
        async move {
            let id = push(&pool, u.id, "wallet.frozen", json!({})).await;
            sqlx::query("UPDATE notifications SET status='failed', attempts=6, last_error=$2, scheduled_at = now() - $3::interval WHERE id=$1")
                .bind(id).bind(err).bind(age).execute(&pool).await.unwrap();
            id
        }
    };
    let recent = mk("smtp down", "1 hour").await;
    let bad = mk("bad address", "1 hour").await;
    let old = mk("smtp down", "10 days").await;
    assert_eq!(
        call(
            &pool,
            "POST",
            "/admin/notifications/requeue",
            &ck(&u.token),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (s, _, v) = call(
        &pool,
        "POST",
        "/admin/notifications/requeue",
        &ck(&st.token),
        None,
    )
    .await;
    assert_eq!((s, &v["requeued"]), (StatusCode::OK, &json!(1)));
    let r: (String, i16) =
        sqlx::query_as("SELECT status::text, attempts FROM notifications WHERE id=$1")
            .bind(recent)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(r, ("pending".into(), 1), "不歸零，推播不重送");
    assert_eq!(row(&pool, bad).await.0, "failed");
    assert_eq!(row(&pool, old).await.0, "failed");
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action='notification.requeue'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn prefs_and_unsubscribe_tokens(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    for bad in [
        json!({"email_claims": false}),
        json!({"email_birthdays": false}),
        json!({"email_gifts": "no"}),
    ] {
        let (s, ..) = call(
            &pool,
            "PATCH",
            "/me",
            &ck(&u.token),
            Some(json!({"notification_prefs": bad})),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let (s, _, me) = call(
        &pool,
        "PATCH",
        "/me",
        &ck(&u.token),
        Some(json!({"notification_prefs": {"email_social": false}})),
    )
    .await;
    assert_eq!(
        (s, &me["notification_prefs"]),
        (StatusCode::OK, &json!({"email_social": false}))
    );
    // 'c' 關送禮進度、'b' 關社交；舊的 'u' 不再有效
    let post = |t: String| {
        call(
            &pool,
            "POST",
            "/unsubscribe",
            &[],
            Some(json!({"token": t})),
        )
    };
    assert_eq!(
        post(wishly_api::account::unsub_token('c', u.id)).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        post(wishly_api::account::unsub_token('u', u.id)).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let p: Value = sqlx::query_scalar("SELECT notification_prefs FROM users WHERE id=$1")
        .bind(u.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(p, json!({"email_social": false, "email_gifts": false}));
    let (s, ..) = call(
        &pool,
        "PATCH",
        "/me",
        &ck(&u.token),
        Some(json!({"notification_prefs": {"inbox_gifts": false, "inbox_social": false}})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    // 舊鍵遷移後的預設是空物件
    let n = user(&pool, "n").await;
    let d: Value = sqlx::query_scalar("SELECT notification_prefs FROM users WHERE id=$1")
        .bind(n.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(d, json!({}));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn enqueue_helpers(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 3).await;
    let (_, claim) = user_claim(&pool, it, 1).await;
    // 會員認領確認：立即排入，email 的延後由 worker 處理
    notify::enqueue_claim_confirmation(&pool, claim)
        .await
        .unwrap();
    let (secs, p): (f64, Value) = sqlx::query_as("SELECT extract(epoch FROM scheduled_at - now())::float8, payload FROM notifications WHERE kind='claim.confirmation'").fetch_one(&pool).await.unwrap();
    assert!(secs <= 1.0);
    assert_eq!(p["claim_id"], json!(claim));
    // 個人清單 -> owner_id；payload 併入 wishlist_id
    notify::enqueue_owner(&pool, wl.id, "owner.funded", json!({"item_id": it}))
        .await
        .unwrap();
    let (to, p): (Uuid, Value) =
        sqlx::query_as("SELECT user_id, payload FROM notifications WHERE kind='owner.funded'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((to, &p["wishlist_id"]), (owner.id, &json!(wl.id)));
    // 組織清單 -> 未停用的 owner / coordinator，不含 volunteer 與已停用者
    let o = org(&pool, owner.id, "verified").await;
    let (co, vol, off) = (
        user(&pool, "co").await,
        user(&pool, "v").await,
        user(&pool, "off").await,
    );
    member(&pool, o, owner.id, "owner").await;
    member(&pool, o, co.id, "coordinator").await;
    member(&pool, o, vol.id, "volunteer").await;
    member(&pool, o, off.id, "coordinator").await;
    sqlx::query("UPDATE org_members SET disabled_at=now() WHERE user_id=$1")
        .bind(off.id)
        .execute(&pool)
        .await
        .unwrap();
    let pm = permit(&pool, o, "approved", 30).await;
    let (ev, _) = event(&pool, o).await;
    let site = site(&pool, o, owner.id, ev, pm, "active").await;
    notify::enqueue_owner(&pool, site.id, "owner.shipped", json!({}))
        .await
        .unwrap();
    let mut got: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM notifications WHERE kind='owner.shipped'")
            .fetch_all(&pool)
            .await
            .unwrap();
    got.sort();
    let mut want = vec![owner.id, co.id];
    want.sort();
    assert_eq!(got, want);
    notify::enqueue_org_owners(&pool, o, "org.permit_reviewed", json!({"org_id": o}))
        .await
        .unwrap();
    let mut got: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM notifications WHERE kind='org.permit_reviewed'")
            .fetch_all(&pool)
            .await
            .unwrap();
    got.sort();
    assert_eq!(got, want, "組織通知發給 owner 與 coordinator");
    // 據點暫停：認領者每人一筆
    let sit: Uuid = sqlx::query_scalar("INSERT INTO wishlist_items(wishlist_id,title,qty_needed,category,urgency) VALUES($1,'物資',5,'water','high') RETURNING id")
        .bind(site.id).fetch_one(&pool).await.unwrap();
    let (_, c1) = user_claim(&pool, sit, 1).await;
    let (_, c2) = user_claim(&pool, sit, 1).await;
    notify::enqueue_site_paused(&pool, &[site.id])
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE kind='site.paused'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let _ = (c1, c2);
    assert_eq!(n, 2);
}

/// 主列寄送失敗重試時，已併入的品項不能遺失（被併入的列已標 sent，不會再寄）
#[sqlx::test(migrations = "../../db/migrations")]
async fn bundled_items_survive_primary_retry(pool: PgPool) {
    init();
    let u = user(&pool, "a").await;
    let wl = wishlist(&pool, u.id, Default::default()).await;
    for t in ["甲", "乙", "丙"] {
        let it = item(&pool, wl.id, t, 1).await;
        push(
            &pool,
            u.id,
            "claim.expired",
            json!({"wishlist_id": wl.id, "item_id": it}),
        )
        .await;
    }
    notify::tick_at(&pool, noon()).await.unwrap();
    let (status, items): (String, Value) = sqlx::query_as("SELECT status::text, payload->'more_items' FROM notifications WHERE last_error NOT LIKE 'bundled:%'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(status, "pending", "SMTP 不通，主列留待重試");
    assert_eq!(items.as_array().unwrap().len(), 2);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn in_app_only_kinds_never_email_members(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    let from = user(&pool, "阿花").await;
    let wl = wishlist(&pool, u.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 1).await;
    let (_, c) = user_claim(&pool, it, 1).await;
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap();
    let ids = [
        push(
            &pool,
            u.id,
            "friend.accepted",
            json!({"from_user": from.id}),
        )
        .await,
        push(
            &pool,
            u.id,
            "item.reopened",
            json!({"wishlist_id": wl.id, "item_id": it}),
        )
        .await,
        push(
            &pool,
            u.id,
            "claim.cancelled_by_donor",
            json!({"wishlist_id": wl.id, "item_id": it}),
        )
        .await,
        push(&pool, u.id, "topup.expired", json!({})).await,
        push(
            &pool,
            u.id,
            "claim.confirmation",
            json!({"wishlist_id": wl.id, "item_id": it, "claim_id": c}),
        )
        .await,
    ];
    notify::tick_at(&pool, noon()).await.unwrap();
    for id in ids {
        let (st, err, _, inbox, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), err.as_deref(), inbox),
            ("cancelled", Some("in-app only"), true)
        );
    }
    let t: String = sqlx::query_scalar("SELECT inbox_title FROM notifications WHERE id=$1")
        .bind(ids[0])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(t, "阿花 接受了你的好友邀請");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn legacy_guest_still_gets_email_for_in_app_only_kinds(pool: PgPool) {
    init();
    let g: Uuid = sqlx::query_scalar("INSERT INTO guests (guest_token_hash, display_name, email) VALUES (sha256('legacy'::bytea), '舊訪客', 'g@example.com') RETURNING id").fetch_one(&pool).await.unwrap();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 1).await;
    let id: Uuid = sqlx::query_scalar("INSERT INTO notifications (guest_id, channel, kind, payload, created_at) VALUES ($1,'email','item.reopened',$2, now() - interval '11 minutes') RETURNING id")
        .bind(g).bind(json!({"wishlist_id": wl.id, "item_id": it})).fetch_one(&pool).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    let (st, _, attempts, inbox, _) = row(&pool, id).await;
    assert_eq!(
        (st.as_str(), attempts, inbox),
        ("pending", 1, false),
        "沒有站內，照常嘗試寄信"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn daytime_tier_waits_for_nine_unless_deadline_is_sooner(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 5).await;
    let u = user(&pool, "u").await;
    let (_, soon) = user_claim(&pool, it, 1).await;
    let (_, later) = user_claim(&pool, it, 1).await;
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap();
    // 台北 23:00；soon 在 09:00 前到期，later 在 09:00 後
    let now = Utc.with_ymd_and_hms(2026, 10, 31, 15, 0, 0).unwrap();
    let u2 = user(&pool, "u2").await; // 兩位收件人：同一人的提醒會互相合併
    let reminder = |to: Uuid, claim: Uuid, at: chrono::DateTime<Utc>| {
        let pool = pool.clone();
        async move {
            let db_at: String = sqlx::query_scalar(
                "UPDATE claims SET expires_at=$2 WHERE id=$1 RETURNING to_jsonb(expires_at)#>>'{}'",
            )
            .bind(claim)
            .bind(at)
            .fetch_one(&pool)
            .await
            .unwrap();
            push(
                &pool,
                to,
                "claim.purchase_reminder",
                json!({"claim_id": claim, "expires_at": db_at}),
            )
            .await
        }
    };
    let urgent = reminder(
        u.id,
        soon,
        Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap(),
    )
    .await;
    let relaxed = reminder(
        u2.id,
        later,
        Utc.with_ymd_and_hms(2026, 11, 1, 6, 0, 0).unwrap(),
    )
    .await;
    let cancelled = push(
        &pool,
        u.id,
        "claim.cancelled_by_owner",
        json!({"wishlist_id": wl.id, "item_id": it}),
    )
    .await;
    notify::tick_at(&pool, now).await.unwrap();
    assert_eq!(row(&pool, urgent).await.2, 1, "趕不及 09:00：立刻寄");
    for id in [relaxed, cancelled] {
        let (st, _, attempts, inbox, _) = row(&pool, id).await;
        assert_eq!(
            (st.as_str(), attempts, inbox),
            ("pending", 0, true),
            "email 等 09:00，站內立即"
        );
    }
    // 可關閉 / 不可關閉：關掉送禮進度 email 也不影響這一級
    sqlx::query("UPDATE users SET notification_prefs='{\"email_gifts\": false}' WHERE id=$1")
        .bind(u.id)
        .execute(&pool)
        .await
        .unwrap();
    let c2 = push(
        &pool,
        u.id,
        "claim.item_removed",
        json!({"wishlist_id": wl.id}),
    )
    .await;
    notify::tick_at(&pool, noon()).await.unwrap();
    assert_eq!(row(&pool, c2).await.2, 1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn item_change_is_in_app_now_and_email_waits_ten_minutes(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 5).await;
    let (_, claim) = user_claim(&pool, it, 1).await;
    let uid: Uuid = sqlx::query_scalar("SELECT user_id FROM claims WHERE id=$1")
        .bind(claim)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap();
    notify::enqueue_item_changed(&pool, it).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    let (id, st, inbox, attempts, secs): (Uuid, String, bool, i16, f64) = sqlx::query_as(
        "SELECT id, status::text, inbox_at IS NOT NULL, attempts, extract(epoch FROM scheduled_at - now())::float8 FROM notifications WHERE user_id=$1").bind(uid).fetch_one(&pool).await.unwrap();
    assert_eq!((st.as_str(), inbox, attempts), ("pending", true, 0));
    assert!((590.0..=601.0).contains(&secs), "{secs}");
    // 窗口內取消：email 不寄，站內保留
    sqlx::query("UPDATE claims SET status='cancelled' WHERE id=$1")
        .bind(claim)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE notifications SET created_at = now() - interval '11 minutes', scheduled_at = now() WHERE id=$1").bind(id).execute(&pool).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    let (st, err, _, inbox, _) = row(&pool, id).await;
    assert_eq!(
        (st.as_str(), err.as_deref(), inbox),
        ("cancelled", Some("no longer supporting item"), true)
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn every_item_edit_reaches_inbox_but_email_is_merged_and_rate_limited(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let it = item(&pool, wl.id, "禮物", 5).await;
    let (_, claim) = user_claim(&pool, it, 1).await;
    let uid: Uuid = sqlx::query_scalar("SELECT user_id FROM claims WHERE id=$1")
        .bind(claim)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM notifications")
        .execute(&pool)
        .await
        .unwrap();
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(uid)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let inbox = "SELECT count(*) FROM notifications WHERE user_id=$1 AND inbox_at IS NOT NULL";

    // 連改三次：每次都有站內通知，email 都還在等
    for n in 1..=3 {
        notify::enqueue_item_changed(&pool, it).await.unwrap();
        notify::tick_at(&pool, noon()).await.unwrap();
        assert_eq!(count(inbox).await, n);
    }
    assert_eq!(
        count("SELECT count(*) FROM notifications WHERE user_id=$1 AND attempts > 0").await,
        0
    );

    // 窗口過後：三筆只推播一次（會員不寄信，主列標 push only），其餘併入，站內全保留
    sqlx::query("UPDATE notifications SET created_at = now() - interval '11 minutes', scheduled_at = now() WHERE user_id=$1").bind(uid).execute(&pool).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    assert_eq!(
        count("SELECT count(*) FROM notifications WHERE user_id=$1 AND status='sent' AND last_error='push only'").await,
        1
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM notifications WHERE user_id=$1 AND last_error LIKE 'bundled:%'"
        )
        .await,
        2
    );
    assert_eq!(count(inbox).await, 3);

    // 剛寄出過：再改一次，站內照常，email 要等滿 1 小時
    sqlx::query(
        "UPDATE notifications SET status='sent', sent_at=now(), last_error=NULL WHERE user_id=$1",
    )
    .bind(uid)
    .execute(&pool)
    .await
    .unwrap();
    notify::enqueue_item_changed(&pool, it).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    assert_eq!(count(inbox).await, 4);
    let secs: f64 = sqlx::query_scalar("SELECT extract(epoch FROM scheduled_at - now())::float8 FROM notifications WHERE user_id=$1 AND status='pending'").bind(uid).fetch_one(&pool).await.unwrap();
    assert!((3590.0..=3601.0).contains(&secs), "{secs}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn bundling_skips_rows_leased_by_another_worker(pool: PgPool) {
    init();
    let owner = user(&pool, "o").await;
    let u = user(&pool, "u").await;
    let wl = wishlist(&pool, owner.id, ListOpts::default()).await;
    let mut ids = vec![];
    for t in ["甲", "乙", "丙"] {
        let it = item(&pool, wl.id, t, 1).await;
        ids.push(
            push(
                &pool,
                u.id,
                "claim.expired",
                json!({"wishlist_id": wl.id, "item_id": it}),
            )
            .await,
        );
    }
    // 丙被另一個 worker 領走（租約中，尚未到期）
    sqlx::query("UPDATE notifications SET lease_id = gen_random_uuid(), lease_until = now() + interval '5 minutes', scheduled_at = now() + interval '5 minutes' WHERE id = $1")
        .bind(ids[2]).execute(&pool).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    let foreign = row(&pool, ids[2]).await;
    assert_eq!(foreign.0, "pending", "別人租約中的列不可被合併");
    assert!(foreign.1.is_none());
    // 本批的兩列照常合併成一封
    let sent = [row(&pool, ids[0]).await, row(&pool, ids[1]).await];
    assert_eq!(
        sent.iter()
            .filter(|r| r.0 == "sent" && r.1.as_deref().is_some_and(|e| e.starts_with("bundled:")))
            .count(),
        1
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn cancelled_primary_requeues_bundled_members(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    // 主列的認領已不存在 -> cancelled；成員先前已被併入
    let primary = push(
        &pool,
        u.id,
        "claim.confirmation",
        json!({"claim_id": Uuid::new_v4(), "more_items": ["乙"]}),
    )
    .await;
    let member = push(
        &pool,
        u.id,
        "claim.confirmation",
        json!({"claim_id": Uuid::new_v4()}),
    )
    .await;
    sqlx::query("UPDATE notifications SET status='sent', sent_at=now(), last_error='bundled:'||$2::text WHERE id=$1")
        .bind(member).bind(primary).execute(&pool).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    assert_eq!(row(&pool, primary).await.0, "cancelled");
    let m = row(&pool, member).await;
    assert_eq!(
        (m.0.as_str(), m.1),
        ("pending", None),
        "成員放回 pending 由各自重驗"
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn muted_primary_keeps_bundled_members(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    sqlx::query("UPDATE users SET notification_prefs='{\"email_gifts\": false}' WHERE id=$1")
        .bind(u.id)
        .execute(&pool)
        .await
        .unwrap();
    let wl = wishlist(&pool, u.id, ListOpts::default()).await;
    let mut ids = vec![];
    for t in ["甲", "乙"] {
        let it = item(&pool, wl.id, t, 1).await;
        ids.push(push(&pool, u.id, "claim.expired", json!({"item_id": it})).await);
    }
    notify::tick_at(&pool, noon()).await.unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    let rows = [row(&pool, ids[0]).await, row(&pool, ids[1]).await];
    assert_eq!(
        rows.iter().filter(|r| r.3).count(),
        1,
        "站內不重複：{rows:?}"
    );
    assert_eq!(rows.iter().filter(|r| r.0 == "sent").count(), 1, "{rows:?}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn row_queued_earlier_in_tick_is_not_bundled_again(pool: PgPool) {
    init();
    let u = user(&pool, "u").await;
    // 第一列還沒進站內、第二列已進站內：第一列先處理（寫站內、排寄送），第二列不可再把它併走
    let first = push(&pool, u.id, "claim.expired", json!({})).await;
    let second = push(&pool, u.id, "claim.expired", json!({})).await;
    sqlx::query("UPDATE notifications SET scheduled_at = now() - interval '1 minute' WHERE id=$1")
        .bind(first)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE notifications SET inbox_at = now(), inbox_title='t', inbox_link='/', inbox_body='b', inbox_category='gifts' WHERE id=$1")
        .bind(second)
        .execute(&pool)
        .await
        .unwrap();
    notify::tick_at(&pool, noon()).await.unwrap();
    for id in [first, second] {
        let r = row(&pool, id).await;
        // SMTP 不通：各寄各的兩列都停在 pending；被併走的列會是 sent（寄送結果會蓋掉 last_error）
        assert_eq!(r.0, "pending", "不可又寄又被併：{r:?}");
    }
}
