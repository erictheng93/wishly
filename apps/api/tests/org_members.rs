//! 組織成員與邀請：邀請接受流程、email 比對、最後一位 owner 保護與停用。
mod common;
use axum::http::StatusCode;
use common::*;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// 讓使用者擁有已驗證的 email 登入身分
async fn verify(pool: &PgPool, user: Uuid, email: &str) {
    sqlx::query(
        "INSERT INTO auth_identities(user_id,provider,provider_uid,email) VALUES($1,'email',$2,$2)",
    )
    .bind(user)
    .bind(email)
    .execute(pool)
    .await
    .unwrap();
}
async fn invite(
    pool: &PgPool,
    org: Uuid,
    tok: &str,
    email: &str,
    role: &str,
) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "POST",
        &format!("/orgs/{org}/invites"),
        &ck(tok),
        Some(json!({"email":email,"role":role})),
    )
    .await;
    (s, v)
}
fn token_of(v: &Value) -> String {
    v["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string()
}
async fn accept(pool: &PgPool, tok: &str, invite_token: &str) -> (StatusCode, Value) {
    let (s, _, v) = call(
        pool,
        "POST",
        &format!("/org-invites/{invite_token}/accept"),
        &ck(tok),
        None,
    )
    .await;
    (s, v)
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_accept_flow(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    verify(&pool, b.id, "b@x.com").await;
    sqlx::query("UPDATE users SET email='b@x.com' WHERE id=$1")
        .bind(b.id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = invite(&pool, o, &a.token, "B@x.com", "coordinator").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert!(v["url"].as_str().unwrap().contains("/org/invite/"));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE user_id=$1 AND kind='org.invite'",
    )
    .bind(b.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
    let t = token_of(&v);
    let (s, _, p) = call(
        &pool,
        "GET",
        &format!("/org-invites/{t}"),
        &ck(&b.token),
        None,
    )
    .await;
    assert_eq!((s, p["email"].as_str()), (StatusCode::OK, Some("b@x.com")));
    let (s, r) = accept(&pool, &b.token, &t).await;
    assert_eq!(
        (s, r["role"].as_str()),
        (StatusCode::OK, Some("coordinator")),
        "{r}"
    );
    let (_, _, me) = call(&pool, "GET", "/me", &ck(&b.token), None).await;
    assert_eq!(me["orgs"][0]["role"], "coordinator");
    let (s, r) = accept(&pool, &b.token, &t).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (StatusCode::GONE, Some("INVITE_EXPIRED"))
    );
    let (_, _, list) = call(
        &pool,
        "GET",
        &format!("/orgs/{o}/members"),
        &ck(&b.token),
        None,
    )
    .await;
    assert_eq!(list[0]["role"], "owner");
    assert_eq!(list[1]["display_name"], "B");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_email_mismatch(pool: PgPool) {
    let a = user(&pool, "A").await;
    let c = user(&pool, "C").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    verify(&pool, c.id, "c@x.com").await;
    let (_, v) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    let (s, r) = accept(&pool, &c.token, &token_of(&v)).await;
    assert_eq!(
        (s, r["code"].as_str(), r["email"].as_str()),
        (
            StatusCode::FORBIDDEN,
            Some("INVITE_EMAIL_MISMATCH"),
            Some("b@x.com")
        )
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_expired_or_cancelled(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    verify(&pool, b.id, "b@x.com").await;
    let (_, v1) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    let (s, _, _) = call(
        &pool,
        "DELETE",
        &format!("/orgs/{o}/invites/{}", v1["id"].as_str().unwrap()),
        &ck(&a.token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        accept(&pool, &b.token, &token_of(&v1)).await.0,
        StatusCode::GONE
    );
    let (_, v2) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    sqlx::query("UPDATE org_invites SET expires_at=now()-interval '1 second' WHERE id=$1")
        .bind(v2["id"].as_str().unwrap().parse::<Uuid>().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        accept(&pool, &b.token, &token_of(&v2)).await.0,
        StatusCode::GONE
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn disabled_member_can_rejoin_via_invite(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, b.id, "volunteer").await;
    verify(&pool, b.id, "b@x.com").await;
    let uri = format!("/orgs/{o}/members/{}", b.id);
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &uri,
        &ck(&a.token),
        Some(json!({"disabled":true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = invite(&pool, o, &a.token, "b@x.com", "coordinator").await;
    assert_eq!(
        accept(&pool, &b.token, &token_of(&v)).await.0,
        StatusCode::OK
    );
    let (role, off): (String, bool) = sqlx::query_as("SELECT role::text, disabled_at IS NOT NULL FROM org_members WHERE org_id=$1 AND user_id=$2").bind(o).bind(b.id).fetch_one(&pool).await.unwrap();
    assert_eq!((role.as_str(), off), ("coordinator", false));
    let (s, v) = invite(&pool, o, &a.token, "b@x.com", "coordinator").await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("ALREADY_MEMBER"))
    );
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_active_member_is_rejected_without_mail(pool: PgPool) {
    let a = user(&pool, "A").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id=$1")
        .bind(a.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (s, v) = invite(&pool, o, &a.token, &email, "volunteer").await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::CONFLICT, Some("ALREADY_MEMBER"))
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE kind='org.invite'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn reinvite_same_email_invalidates_old_invite(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    verify(&pool, b.id, "b@x.com").await;
    let (_, v1) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    let (_, v2) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    assert_eq!(
        accept(&pool, &b.token, &token_of(&v1)).await.0,
        StatusCode::GONE
    );
    assert_eq!(
        accept(&pool, &b.token, &token_of(&v2)).await.0,
        StatusCode::OK
    );
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notifications WHERE kind='org.invite' AND status='pending'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn last_owner_cannot_demote_or_disable_self(pool: PgPool) {
    let a = user(&pool, "A").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    let uri = format!("/orgs/{o}/members/{}", a.id);
    for b in [json!({"role":"coordinator"}), json!({"disabled":true})] {
        let (s, _, e) = call(&pool, "PATCH", &uri, &ck(&a.token), Some(b)).await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("LAST_OWNER"))
        );
    }
}

/// 兩位 owner 同時互降：組織列鎖把兩個請求串行化，恰好一個成功、另一個 409。
/// 測試先持有組織列鎖，確認兩個請求都卡在鎖上，才放行，結果與排程無關。
#[sqlx::test(migrations = "../../db/migrations")]
async fn concurrent_mutual_demotion_keeps_one_owner(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, b.id, "owner").await;
    let app = test_app(&pool);
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM organizations WHERE id=$1 FOR UPDATE")
        .bind(o)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let patch = |uri: String, tok: String| {
        let app = app.clone();
        tokio::spawn(async move {
            call_app(
                &app,
                "PATCH",
                &uri,
                &ck(&tok),
                Some(json!({"role":"coordinator"})),
            )
            .await
        })
    };
    let h1 = patch(format!("/orgs/{o}/members/{}", b.id), a.token.clone());
    let h2 = patch(format!("/orgs/{o}/members/{}", a.id), b.token.clone());
    // 兩個請求在組織列鎖上排隊（第二個等的是第一個，不是 fixture），所以數等鎖的連線
    wait_until("兩個 PATCH 都卡在組織列鎖", || async {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'")
            .fetch_one(&pool).await.unwrap();
        n >= 2
    }).await;
    tx.commit().await.unwrap();
    let (r1, r2) = (h1.await.unwrap(), h2.await.unwrap());
    let mut codes = [r1.0.as_u16(), r2.0.as_u16()];
    codes.sort();
    assert_eq!(codes, [200, 409], "{} {}", r1.2, r2.2);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM org_members WHERE org_id=$1 AND role='owner' AND disabled_at IS NULL",
    )
    .bind(o)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1, "org-last-owner lock missing: no owner-count guard");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn disabled_member_loses_access_immediately(pool: PgPool) {
    let a = user(&pool, "A").await;
    let c = user(&pool, "C").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, c.id, "coordinator").await;
    let uri = format!("/orgs/{o}");
    assert_eq!(
        call(&pool, "GET", &uri, &ck(&c.token), None).await.0,
        StatusCode::OK
    );
    let (s, _, m) = call(
        &pool,
        "PATCH",
        &format!("{uri}/members/{}", c.id),
        &ck(&a.token),
        Some(json!({"disabled":true})),
    )
    .await;
    assert_eq!((s, m["disabled_at"].is_null()), (StatusCode::OK, false));
    assert_eq!(
        call(&pool, "GET", &uri, &ck(&c.token), None).await.0,
        StatusCode::NOT_FOUND
    );
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action='org.member.update'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn only_owner_manages_members(pool: PgPool) {
    let a = user(&pool, "A").await;
    let c = user(&pool, "C").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, c.id, "coordinator").await;
    let (s, v) = invite(&pool, o, &c.token, "b@x.com", "volunteer").await;
    assert_eq!(
        (s, v["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("ORG_ROLE_REQUIRED"))
    );
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &format!("/orgs/{o}/members/{}", a.id),
        &ck(&c.token),
        Some(json!({"role":"volunteer"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_unregistered_email_is_mailed(pool: PgPool) {
    let a = user(&pool, "A").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    let (s, v) = invite(&pool, o, &a.token, "New.Volunteer@x.com", "volunteer").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let (uid, to): (Option<Uuid>, Option<String>) =
        sqlx::query_as("SELECT user_id, payload->>'to' FROM notifications WHERE kind='org.invite'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((uid, to.as_deref()), (None, Some("new.volunteer@x.com")));
    assert_eq!(wishly_api::notify::tick(&pool).await.unwrap(), 1);
    let (status, err): (String, Option<String>) = sqlx::query_as(
        "SELECT status::text, last_error FROM notifications WHERE kind='org.invite'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((status.as_str(), err), ("sent", None));
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_is_rate_limited_per_inviter(pool: PgPool) {
    let a = user(&pool, "A").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    for i in 0..30 {
        let (s, v) = invite(&pool, o, &a.token, &format!("v{i}@x.com"), "volunteer").await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }
    let (s, v) = invite(&pool, o, &a.token, "v30@x.com", "volunteer").await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM org_invites")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 30);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_inbox_link_opens_the_invite(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    sqlx::query("UPDATE users SET email='b@x.com' WHERE id=$1")
        .bind(b.id)
        .execute(&pool)
        .await
        .unwrap();
    let (s, v) = invite(&pool, o, &a.token, "b@x.com", "volunteer").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    wishly_api::notify::tick(&pool).await.unwrap();
    let link: String = sqlx::query_scalar(
        "SELECT inbox_link FROM notifications WHERE user_id=$1 AND kind='org.invite'",
    )
    .bind(b.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(link, format!("/org/invite/{}", token_of(&v)));
}

/// 離開組織：有效成員可停用自己（不需 owner）；不可藉此改角色 / handle 或動別人。
#[sqlx::test(migrations = "../../db/migrations")]
async fn member_can_leave_org(pool: PgPool) {
    let a = user(&pool, "A").await;
    let c = user(&pool, "C").await;
    let v = user(&pool, "V").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, c.id, "coordinator").await;
    member(&pool, o, v.id, "volunteer").await;
    let (ev, _) = event(&pool, o).await;
    let p = permit(&pool, o, "approved", 30).await;
    let w = site(&pool, o, c.id, ev, p, "active").await.id;
    let can = |uid: Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT can_manage_wishlist(owner_id, org_id, $2) FROM wishlists WHERE id=$1",
            )
            .bind(w)
            .bind(uid)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert!(can(c.id).await);
    let uri = |id: Uuid| format!("/orgs/{o}/members/{id}");
    // 非 owner：改自己的角色 / handle、離開時順便改角色、重新啟用，都不行
    for b in [
        json!({"role":"owner"}),
        json!({"handle":"x"}),
        json!({"disabled":true,"role":"owner"}),
        json!({"disabled":false}),
    ] {
        let (s, _, e) = call(&pool, "PATCH", &uri(c.id), &ck(&c.token), Some(b)).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{e}");
    }
    // 也不能停用別人
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &uri(v.id),
        &ck(&c.token),
        Some(json!({"disabled":true})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    for (tok, id) in [(&c.token, c.id), (&v.token, v.id)] {
        let (s, _, m) = call(
            &pool,
            "PATCH",
            &uri(id),
            &ck(tok),
            Some(json!({"disabled":true})),
        )
        .await;
        assert_eq!(
            (s, m["disabled_at"].is_null()),
            (StatusCode::OK, false),
            "{m}"
        );
        // 離開後已非成員：不能重新啟用自己
        let (s, _, _) = call(
            &pool,
            "PATCH",
            &uri(id),
            &ck(tok),
            Some(json!({"disabled":false})),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    assert!(!can(c.id).await);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_logs WHERE action='org.member.leave' AND diff->>'org_id'=$1::text",
    )
    .bind(o)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 2);
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn one_of_two_owners_can_leave(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, b.id, "owner").await;
    let (s, _, _) = call(
        &pool,
        "PATCH",
        &format!("/orgs/{o}/members/{}", b.id),
        &ck(&b.token),
        Some(json!({"disabled":true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    // 剩下的 A 是最後一位 owner：離開被擋，需先轉讓
    let (s, _, e) = call(
        &pool,
        "PATCH",
        &format!("/orgs/{o}/members/{}", a.id),
        &ck(&a.token),
        Some(json!({"disabled":true})),
    )
    .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("LAST_OWNER"))
    );
}

/// 另一位 owner 已被停權：剩下的唯一有效 owner 不能離開或降級；但可以降級已停權的 owner。
#[sqlx::test(migrations = "../../db/migrations")]
async fn suspended_owner_does_not_count_for_last_owner(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, b.id, "owner").await;
    sqlx::query("UPDATE users SET blocked_at=now() WHERE id=$1")
        .bind(b.id)
        .execute(&pool)
        .await
        .unwrap();
    let uri = format!("/orgs/{o}/members/{}", a.id);
    for body in [json!({"role":"coordinator"}), json!({"disabled":true})] {
        let (s, _, e) = call(&pool, "PATCH", &uri, &ck(&a.token), Some(body)).await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("LAST_OWNER")),
            "{e}"
        );
    }
    let (s, _, e) = call(
        &pool,
        "PATCH",
        &format!("/orgs/{o}/members/{}", b.id),
        &ck(&a.token),
        Some(json!({"role":"coordinator"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{e}");
}

#[sqlx::test(migrations = "../../db/migrations")]
async fn invite_dies_with_inviters_ownership(pool: PgPool) {
    let a = user(&pool, "A").await;
    let b = user(&pool, "B").await;
    let o = org(&pool, a.id, "verified").await;
    member(&pool, o, a.id, "owner").await;
    member(&pool, o, b.id, "owner").await;
    // B 趁還是 owner 時邀請自己的另一個帳號
    let alt = user(&pool, "alt").await;
    verify(&pool, alt.id, "alt@x.com").await;
    let (s, v) = invite(&pool, o, &b.token, "alt@x.com", "owner").await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    let t = token_of(&v);
    let set = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(sql)
                .bind(o)
                .bind(b.id)
                .execute(&pool)
                .await
                .unwrap()
        }
    };
    for sql in [
        "UPDATE org_members SET role='coordinator' WHERE org_id=$1 AND user_id=$2",
        "UPDATE org_members SET role='owner', disabled_at=now() WHERE org_id=$1 AND user_id=$2",
    ] {
        set(sql).await;
        let (s, _, p) = call(
            &pool,
            "GET",
            &format!("/org-invites/{t}"),
            &ck(&alt.token),
            None,
        )
        .await;
        assert_eq!(
            (s, p["code"].as_str()),
            (StatusCode::GONE, Some("INVITE_EXPIRED"))
        );
        let (s, v) = accept(&pool, &alt.token, &t).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::GONE, Some("INVITE_EXPIRED"))
        );
    }
    // 仍是有效 owner 時照常可用
    set("UPDATE org_members SET disabled_at=NULL WHERE org_id=$1 AND user_id=$2").await;
    let (s, v) = accept(&pool, &alt.token, &t).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}
