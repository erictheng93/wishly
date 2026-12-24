//! Email 通知 outbox（寫 notifications，docs/04 4.10），
//! 背景 worker `spawn_worker` 輪詢到期通知，經 SMTP（預設 Mailpit localhost:1025）寄出。
//! 不通知受捐者「有新捐助」（0026 移除 claim.created / claim.digest）：會轟炸收件匣，也破壞驚喜。
use crate::config::Config;
use lettre::{
    message::header::ContentType, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use serde_json::Value;
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

/// 眾籌（P2-A）：通知某品項的捐贈者（status in `statuses` 的認捐，每人一封）。
/// kind：crowdfund.funded / order.shipped / order.delivered / order.failed / funding.expired。
/// payload 帶 wishlist_id 與 item_id；捐贈者本來就知道自己捐了哪個品項，故可寫品項名稱。
pub async fn enqueue_donors<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    item_id: Uuid,
    kind: &str,
    statuses: &[&str],
) -> Result<(), sqlx::Error> {
    let statuses: Vec<String> = statuses.iter().map(|s| s.to_string()).collect();
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT DISTINCT c.user_id, 'email'::notification_channel, $2, jsonb_build_object('wishlist_id', c.wishlist_id, 'item_id', c.item_id)
           FROM contributions c JOIN users u ON u.id = c.user_id
          WHERE c.item_id = $1 AND c.status::text = ANY($3) AND u.deleted_at IS NULL")
        .bind(item_id).bind(kind).bind(&statuses).execute(ex).await?;
    Ok(())
}

/// 通知單一使用者（同交易內的純 INSERT）；kind / payload 見計畫「新增 kinds 與 payload」。
pub async fn enqueue<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    user_id: Uuid,
    kind: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO notifications (user_id, channel, kind, payload) VALUES ($1, 'email'::notification_channel, $2, $3)")
        .bind(user_id).bind(kind).bind(payload).execute(ex).await?;
    Ok(())
}

/// 檢舉結案回饋給登入的檢舉者（訪客 / 匿名無帳號，略過）。payload 只有 outcome；同一人只發一則。
pub async fn enqueue_report_resolved<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    reporters: &[Option<Uuid>],
    outcome: &str,
) -> Result<(), sqlx::Error> {
    let ids: Vec<Uuid> = reporters.iter().flatten().copied().collect();
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT DISTINCT u.id, 'email'::notification_channel, 'report.resolved', jsonb_build_object('outcome', $2::text)
           FROM users u WHERE u.id = ANY($1) AND u.deleted_at IS NULL")
        .bind(&ids).bind(outcome).execute(ex).await?;
    Ok(())
}

/// 會員認領確認：站內立即出現；email 由 worker 延後 10 分鐘（`EMAIL_HOLD_MINUTES`），讓連續認領合併成一封。
pub async fn enqueue_claim_confirmation<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    claim_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT c.user_id, 'email'::notification_channel, 'claim.confirmation',
                jsonb_build_object('wishlist_id', i.wishlist_id, 'item_id', c.item_id, 'claim_id', c.id, 'expires_at', c.expires_at)
           FROM claims c JOIN wishlist_items i ON i.id = c.item_id
          WHERE c.id = $1 AND c.user_id IS NOT NULL")
        .bind(claim_id).execute(ex).await?;
    Ok(())
}

/// 通知清單管理者：個人清單給 owner_id；組織清單給未停用、未停權的 owner / coordinator。payload 併入 wishlist_id。
pub async fn enqueue_owner<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    wishlist_id: Uuid,
    kind: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT r.uid, 'email'::notification_channel, $2, $3::jsonb || jsonb_build_object('wishlist_id', w.id)
           FROM wishlists w
           JOIN LATERAL (
             SELECT w.owner_id AS uid WHERE w.org_id IS NULL
             UNION
             SELECT m.user_id FROM org_members m JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL AND u.blocked_at IS NULL
              WHERE w.org_id IS NOT NULL AND m.org_id = w.org_id AND m.disabled_at IS NULL AND m.role IN ('owner', 'coordinator')
           ) r ON true
          WHERE w.id = $1")
        .bind(wishlist_id).bind(kind).bind(payload).execute(ex).await?;
    Ok(())
}

/// 通知組織的管理者：owner 與 coordinator（未停用、帳號未刪除未停權；volunteer 不收）。
pub async fn enqueue_org_owners<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    org_id: Uuid,
    kind: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT m.user_id, 'email'::notification_channel, $2, $3
           FROM org_members m JOIN users u ON u.id = m.user_id AND u.deleted_at IS NULL AND u.blocked_at IS NULL
          WHERE m.org_id = $1 AND m.disabled_at IS NULL AND m.role IN ('owner', 'coordinator')",
    )
    .bind(org_id)
    .bind(kind)
    .bind(payload)
    .execute(ex)
    .await?;
    Ok(())
}

/// 據點暫停 / 關閉：通知進行中的捐助者（reserved / purchased 認領、pledged 認捐，僅會員），每人每據點一筆。
pub async fn enqueue_site_paused<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    wishlist_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT d.user_id, 'email'::notification_channel, 'site.paused', jsonb_build_object('wishlist_id', d.wishlist_id, 'general', w.event_id IS NULL)
           FROM (SELECT DISTINCT i.wishlist_id, r.user_id
                   FROM wishlist_items i
                   JOIN (SELECT item_id, user_id FROM claims WHERE status IN ('reserved', 'purchased') AND user_id IS NOT NULL
                         UNION SELECT item_id, user_id FROM contributions WHERE status = 'pledged') r ON r.item_id = i.id
                   JOIN users u ON u.id = r.user_id AND u.deleted_at IS NULL
                  WHERE i.wishlist_id = ANY($1)) d
           JOIN wishlists w ON w.id = d.wishlist_id")
        .bind(wishlist_ids).execute(ex).await?;
    Ok(())
}

/// Q13：建立者修改品項內容後，通知進行中的捐助者（reserved / purchased，含有 email 的舊訪客）與眾籌認捐者（pledged）。
/// 每次修改一筆，站內都立即出現；email 由 worker 合併（`EMAIL_HOLD_MINUTES`、`ITEM_EMAIL_COOLDOWN_MINUTES`），內容寄信時才讀最新品項。
pub async fn enqueue_item_changed<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    item_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, guest_id, channel, kind, payload)
         SELECT r.user_id, r.guest_id, 'email'::notification_channel, 'claim.item_changed',
                jsonb_build_object('wishlist_id', i.wishlist_id, 'item_id', i.id, 'crowdfund', i.funding_mode = 'crowdfund')
           FROM wishlist_items i
           JOIN (SELECT user_id, guest_id FROM claims WHERE item_id = $1 AND status IN ('reserved', 'purchased')
                 UNION SELECT user_id, NULL::uuid FROM contributions WHERE item_id = $1 AND status = 'pledged') r ON true
           LEFT JOIN users u ON u.id = r.user_id
           LEFT JOIN guests g ON g.id = r.guest_id
          WHERE i.id = $1
            AND ((u.id IS NOT NULL AND u.deleted_at IS NULL) OR (g.email IS NOT NULL AND g.deleted_at IS NULL)) -- 沒 email 的會員也要有站內通知")
        .bind(item_id).execute(ex).await?;
    Ok(())
}

/// 好友申請通知收件人（kind friend.request）。同一寄件人 24 小時內只通知一次，避免撤回 / 重送洗信；
/// 寄信時才讀寄件人名稱，申請已被撤回 / 處理則取消。
pub async fn enqueue_friend_request<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    to_user: Uuid,
    from_user: Uuid,
    request_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, channel, kind, payload)
         SELECT $1, 'email'::notification_channel, 'friend.request',
                jsonb_build_object('request_id', $3::uuid, 'from_user', $2::uuid)
          WHERE NOT EXISTS (SELECT 1 FROM notifications
                             WHERE user_id = $1 AND kind = 'friend.request'
                               AND payload->>'from_user' = $2::text
                               AND created_at > now() - interval '24 hours')",
    )
    .bind(to_user)
    .bind(from_user)
    .bind(request_id)
    .execute(ex)
    .await?;
    Ok(())
}

/// Q12：認領購買期限提醒，截止前 24 小時一封（只排還在未來的；原本另有 3 天前一封，為減少信件已拿掉）。
/// payload 記下排程時的 expires_at；寄信時若捐助已不是 reserved 或期限已改（延長），worker 會取消不寄。
pub async fn enqueue_purchase_reminders<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    claim_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO notifications (user_id, guest_id, channel, kind, payload, scheduled_at)
         SELECT c.user_id, c.guest_id, 'email'::notification_channel, 'claim.purchase_reminder',
                jsonb_build_object('wishlist_id', i.wishlist_id, 'item_id', c.item_id, 'claim_id', c.id, 'expires_at', c.expires_at),
                c.expires_at - interval '24 hours'
           FROM claims c JOIN wishlist_items i ON i.id = c.item_id
          WHERE c.id = ANY($1) AND c.status = 'reserved' AND c.expires_at - interval '24 hours' > now()")
        .bind(claim_ids).execute(ex).await?;
    Ok(())
}

static CF_MAIL_CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(0) // 維持原行為（每次新連線）；只省下憑證載入。測試跨 runtime 時閒置連線會失效
        .build()
        .expect("cloudflare mail http client")
});

/// 唯一寄信點。設了 CF_ACCOUNT_ID + CF_EMAIL_API_TOKEN 就走 Cloudflare Email Service REST API
/// （production 啟動時強制要求）；否則 dev 走 SMTP → Mailpit。錯誤字串不含 token。
pub async fn send_mail(cfg: &Config, to: &str, subject: &str, body: &str) -> Result<(), String> {
    if let (Some(acct), Some(tok)) = (&cfg.cf_account_id, &cfg.cf_email_api_token) {
        let url = cfg.cloudflare_url(&format!("/accounts/{acct}/email/sending/send"))?;
        let r = CF_MAIL_CLIENT
            .post(url).bearer_auth(tok)
            .json(&serde_json::json!({ "from": cfg.mail_from, "to": to, "subject": subject, "text": body }))
            .send().await.map_err(|e| e.without_url().to_string())?;
        let status = r.status();
        let v: Value = r.json().await.unwrap_or(Value::Null);
        // 2xx 且 success != false 才算成功；永久退信也視為失敗
        if status.is_success()
            && v["success"] != false
            && v["result"]["permanent_bounces"]
                .as_array()
                .is_none_or(|a| a.is_empty())
        {
            return Ok(());
        }
        return Err(format!("cloudflare email {status}: {}", v["errors"]));
    }
    let msg = Message::builder()
        .from(cfg.mail_from.parse().map_err(|e| format!("{e}"))?)
        .to(to.parse().map_err(|e| format!("{e}"))?)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(body.to_string())
        .map_err(|e| e.to_string())?;
    AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(cfg.smtp_host.clone())
        .port(cfg.smtp_port)
        .build()
        .send(msg)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 送出佇列的待寄工作
enum Job {
    Mail(Outbound),
    Push(Uuid, String, String),
}

/// 佇列容量 40：寄送端滿載時最壞排空時間約 (40+5)×15s/5 ≈ 135 秒，遠小於 6 分鐘租約，
/// 排進佇列的信在租約到期前一定寄完（或失敗退避）；塞不進去的信不處理，租約到期後會被重新領取。
const SEND_QUEUE: usize = 40;

pub fn spawn_worker(pool: PgPool) {
    // 寄送由獨立的長駐 task 負責，SMTP 卡住不會拖慢下一輪站內信掃描
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Job>(SEND_QUEUE);
    let p = pool.clone();
    tokio::spawn(async move {
        let jobs =
            futures_util::stream::unfold(
                &mut rx,
                |rx| async move { rx.recv().await.map(|j| (j, rx)) },
            );
        futures_util::StreamExt::for_each_concurrent(jobs, SEND_CONCURRENCY, |j| {
            let p = &p;
            async move {
                match j {
                    Job::Mail(o) => {
                        if let Err(e) = deliver(p, o).await {
                            tracing::warn!(error = %e, "notify deliver");
                        }
                    }
                    Job::Push(u, title, path) => crate::push::deliver(p, u, &title, &path).await,
                }
            }
        })
        .await;
    });
    tokio::spawn(async move {
        let mut idle = 1; // 秒
        loop {
            // 沒東西可寄就逐步放慢到 5 秒一次（閒置時每秒一次輪詢占了背景往返的九成）；一有工作立刻回到每秒
            idle = match tick_db(&pool, chrono::Utc::now()).await {
                Ok((0, ..)) => (idle + 1).min(5),
                Ok((_, out, pushes)) => {
                    enqueue_jobs(&pool, &tx, out, pushes).await;
                    1
                }
                Err(e) => {
                    tracing::warn!(error = %e, "notify worker");
                    idle
                }
            };
            tokio::time::sleep(Duration::from_secs(idle)).await; // pending 掃描走 notifications_due_idx
        }
    });
}

/// 排進寄送佇列。塞不下的信留在 pending（站內信已寫入），租約到期後重新領取：退還本次嘗試，
/// 並一併扣下它的推播——下次領取時 attempts 又是 1，推播在那時才送，不會送兩次。
async fn enqueue_jobs(
    pool: &PgPool,
    tx: &tokio::sync::mpsc::Sender<Job>,
    out: Vec<Outbound>,
    mut pushes: Vec<PushJob>,
) {
    for o in out {
        let id = o.id;
        if tx.try_send(Job::Mail(o)).is_err() {
            tracing::warn!("notify send queue full, mail deferred to lease expiry");
            pushes.retain(|p| p.0 != id);
            if let Err(e) =
                sqlx::query("UPDATE notifications SET attempts = attempts - 1 WHERE id = $1")
                    .bind(id)
                    .execute(pool)
                    .await
            {
                tracing::warn!(error = %e, "notify attempt refund");
            }
        }
    }
    for (_, u, t, path) in pushes {
        if tx.try_send(Job::Push(u, t, path)).is_err() {
            tracing::warn!("notify send queue full, push dropped");
        }
    }
}

/// 最後一欄 has_inbox：領取時已寫過站內信（安靜時段延後的 email、重試），不再改站內欄位也不再發訊號。
type PendingNotification = (
    Uuid,
    Option<Uuid>,
    Option<Uuid>,
    String,
    String,
    Value,
    i16,
    bool,
);

/// DB 階段做完、等待寄出的 email（寄送與 DB 工作分開，SMTP 卡住不能擋住站內通知）。
struct Outbound {
    id: Uuid,
    kind: String,
    to: String,
    subject: String,
    body: String,
    attempts: i16,
}

/// 品項變更（與舊訪客的認領確認）：站內立即出現，email 從建立起延後這麼久，讓連續操作合併、已取消的不寄。
const EMAIL_HOLD_MINUTES: i32 = 10;
/// 同一人同一品項寄出 email 後，至少隔這麼久才寄下一封：品項被反覆修改時不會變成郵件轟炸。站內不受影響。
const ITEM_EMAIL_COOLDOWN_MINUTES: i32 = 60;

/// 同時寄送上限
const SEND_CONCURRENCY: usize = 5;

/// 寄送失敗最多嘗試次數（含第一次）；超過標 failed。
pub const MAX_ATTEMPTS: i16 = 6;

/// 第 `attempts` 次失敗後到下一次嘗試的等待：1m / 5m / 30m / 2h / 6h。
pub fn backoff(attempts: i16) -> Duration {
    const STEPS: [u64; 5] = [60, 300, 1800, 7200, 21600];
    Duration::from_secs(STEPS[(attempts.max(1) as usize - 1).min(STEPS.len() - 1)])
}

/// 通知類別：決定能否關閉與是否遵守安靜時段。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    /// 帳務、安全、治理、會造成損失者：不可關閉、email 不延後
    Account,
    /// 送禮進度：偏好 `email_gifts` / `inbox_gifts`
    Gifts,
    /// 好友與生日：偏好 `email_social` / `inbox_social`
    Social,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::Account => "account",
            Category::Gifts => "gifts",
            Category::Social => "social",
        }
    }
}

/// 站內信內文：取 email 內文，去掉含連結（`://`）的行與空行。
pub fn inbox_body(email_body: &str) -> String {
    email_body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("://"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn category(kind: &str) -> Category {
    let head = kind.split('.').next().unwrap_or("");
    if matches!(head, "auth" | "org" | "account" | "wallet" | "topup")
        || matches!(
            kind,
            "staff.digest"
                | "cash_refund.updated"
                | "wishlist.moderated"
                | "report.resolved"
                | "support.replied"
                | "support.new"
                | "order.failed"
                | "order.partial_refund"
                | "funding.expired"
                | "funding.released"
                | "item.removed"
                | "claim.purchase_reminder"
                | "claim.cancelled_by_owner"
                | "claim.list_closed"
                | "claim.item_removed"
                | "wishlist.closing"
                | "site.paused"
        )
    {
        Category::Account
    } else if matches!(head, "friend" | "birthday")
        || kind == "profile.date_soon"
        || kind == "wishlist.supported"
    {
        Category::Social
    } else {
        Category::Gifts
    }
}

/// Email 分級（站內通知不受影響；規則與理由見 docs/notification-policy.md）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EmailTier {
    /// 不可關閉，立刻寄（夜間也寄）
    Immediate,
    /// 不可關閉，安靜時段延後到 09:00
    Daytime,
    /// 預設開、可關閉，安靜時段延後到 09:00
    Optional,
    /// 會員不寄 email，只留站內（舊訪客沒有站內，照常寄）
    InAppOnly,
    /// 會員不寄 email，但照 Optional 的時機推播（舊訪客照常寄）
    PushOnly,
}

pub fn email_tier(kind: &str) -> EmailTier {
    match kind {
        // 送禮進度：打開 App 就看得到，錯過也沒有損失（送達、失敗仍寄）；有時效，推播保留
        "claim.item_changed" | "crowdfund.funded" | "order.shipped" | "owner.funded"
        | "owner.shipped" => EmailTier::PushOnly,
        "claim.confirmation"
        | "friend.accepted"
        | "item.reopened"
        | "claim.cancelled_by_donor"
        | "topup.expired"
        | "wishlist.supported"
        | "report.resolved"
        | "support.replied"
        | "profile.date_soon" => EmailTier::InAppOnly,
        "claim.purchase_reminder"
        | "claim.list_closed"
        | "claim.cancelled_by_owner"
        | "claim.item_removed"
        | "support.new" => EmailTier::Daytime,
        _ if category(kind) == Category::Account => EmailTier::Immediate,
        _ => EmailTier::Optional,
    }
}

/// 所有會被 render 的 kind（單元測試用它確認四語文案齊全）。新增 kind 時一併加進這裡、`category`、`email_tier`、`inbox_link` 與 docs/notification-policy.md。
pub const KINDS: &[&str] = &[
    "auth.password_changed",
    "auth.new_device",
    "auth.mfa_reset",
    "auth.identity_linked",
    "auth.identity_unlinked",
    "auth.mfa_enabled",
    "auth.recovery_regenerated",
    "org.invite",
    "org.permit_revoked",
    "org.permit_expired",
    "org.permit_expiring",
    "org.review",
    "org.permit_rejected",
    "org.permit_reviewed",
    "org.event_hidden",
    "org.event_restored",
    "crowdfund.funded",
    "order.shipped",
    "order.delivered",
    "order.failed",
    "order.partial_refund",
    "funding.expired",
    "funding.released",
    "item.removed",
    "claim.thank_you",
    "claim.receipt_received",
    "claim.confirmation",
    "claim.item_removed",
    "claim.item_changed",
    "claim.purchase_reminder",
    "claim.list_closed",
    "claim.expired",
    "claim.cancelled_by_owner",
    "claim.cancelled_by_donor",
    "item.reopened",
    "wishlist.closing",
    "site.paused",
    "owner.funded",
    "owner.shipped",
    "owner.delivered",
    "owner.order_failed",
    "event.summary",
    "friend.request",
    "friend.accepted",
    "birthday.friend",
    "birthday.nudge",
    "wishlist.supported",
    "profile.date_soon",
    "topup.credited",
    "topup.expired",
    "cash_refund.updated",
    "wallet.frozen",
    "wallet.unfrozen",
    "wallet.chargeback",
    "wishlist.moderated",
    "report.resolved",
    "support.replied",
    "support.new",
    "account.suspended",
    "account.restored",
    "staff.digest",
];

/// 站內通知點擊後的前端相對路徑。
pub fn inbox_link(kind: &str, payload: &Value) -> String {
    let org = payload["org_id"].as_str().unwrap_or("");
    match kind {
        "claim.thank_you" | "claim.receipt_received" => match payload["claim_id"].as_str() {
            Some(id) => format!("/me/claims?claim={id}"),
            None => "/me/claims".into(),
        },
        "claim.confirmation"
        | "claim.cancelled_by_owner"
        | "claim.purchase_reminder"
        | "claim.expired"
        | "claim.list_closed"
        | "claim.item_removed"
        | "site.paused" => "/me/claims".into(),
        "claim.item_changed" if payload["crowdfund"] == true => "/me/wallet".into(),
        "claim.item_changed" => "/me/claims".into(),
        "crowdfund.funded"
        | "order.shipped"
        | "order.delivered"
        | "order.failed"
        | "order.partial_refund"
        | "funding.expired"
        | "funding.released"
        | "item.removed"
        | "topup.credited"
        | "topup.expired"
        | "cash_refund.updated"
        | "wallet.frozen"
        | "wallet.unfrozen"
        | "wallet.chargeback" => "/me/wallet".into(),
        "friend.request" | "friend.accepted" => "/friends".into(),
        "birthday.friend" => match payload["slug"].as_str() {
            Some(s) => format!("/s/{s}"),
            None => "/friends".into(),
        },
        "birthday.nudge" => "/lists/new".into(),
        "profile.date_soon" => match payload["handle"].as_str().or(payload["owner_id"].as_str()) {
            Some(h) => format!("/u/{h}"),
            None => "/friends".into(),
        },
        "wishlist.supported" | "item.reopened" | "wishlist.closing" => {
            match payload["wishlist_id"].as_str() {
                Some(w) => format!("/lists/{w}/edit"),
                None => "/dashboard".into(),
            }
        }
        "auth.password_changed"
        | "auth.new_device"
        | "auth.identity_linked"
        | "auth.identity_unlinked"
        | "auth.mfa_enabled"
        | "auth.recovery_regenerated"
        | "account.suspended"
        | "account.restored" => "/settings".into(),
        "report.resolved" => "/me/notifications".into(),
        "support.replied" => "/support".into(),
        "support.new" => "/admin/support".into(),
        "auth.mfa_reset" | "staff.digest" => "/admin".into(),
        "org.permit_revoked"
        | "org.permit_rejected"
        | "org.permit_expired"
        | "org.permit_expiring"
        | "org.permit_reviewed" => {
            format!("/orgs/{org}#permits")
        }
        "org.event_hidden" | "org.event_restored" => format!("/orgs/{org}"),
        // 邀請頁要帶權杖；payload.url 是完整網址，站內信只放相對路徑
        "org.invite" => payload["url"]
            .as_str()
            .and_then(|u| u.find("/org/invite/").map(|i| u[i..].to_string()))
            .unwrap_or_else(|| "/org/apply".into()),
        "org.review" => "/org/apply".into(),
        _ => "/dashboard".into(),
    }
}

/// 安靜時段（台北 21:00–09:00）：回傳應延後到的下一個 09:00（UTC）；不在時段內回 None。
pub fn quiet_until(now: chrono::DateTime<chrono::Utc>) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::Timelike;
    let local = now + chrono::Duration::hours(8);
    let h = local.hour();
    if (9..21).contains(&h) {
        return None;
    }
    let day = if h >= 21 {
        local.date_naive() + chrono::Duration::days(1)
    } else {
        local.date_naive()
    };
    let at = day.and_hms_opt(9, 0, 0)?.and_utc() - chrono::Duration::hours(8);
    Some(at)
}

async fn set_status(pool: &PgPool, id: Uuid, status: &str, err: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE notifications SET status = $2::notification_status, last_error = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(err)
    .execute(pool)
    .await?;
    Ok(())
}

/// 處理一批到期通知；回傳領取筆數。順序固定：
/// 領取（租約 6 分鐘）→ 收件人 → 寄前重驗 → 驚喜把關 → 合併 → render → 寫站內信 + 發訊號 → 延後 email 與推播（安靜時段、合併窗口）→ 排推播 → email 偏好靜音 → 寄送 / 退避。
/// 站內信不受安靜時段影響；安靜時段只延後 email。
pub async fn tick(pool: &PgPool) -> Result<usize, sqlx::Error> {
    tick_at(pool, chrono::Utc::now()).await
}

/// `tick` 的可注入時鐘版本（只影響安靜時段判斷），測試用。回傳時 DB 與寄送兩階段都已完成。
pub async fn tick_at(
    pool: &PgPool,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<usize, sqlx::Error> {
    let (n, out, pushes) = tick_db(pool, now).await?;
    tokio::join!(send_all(pool, out), push_all(pool, pushes));
    Ok(n)
}

/// (通知 id, user_id, 標題, 站內路徑)
type PushJob = (Uuid, Uuid, String, String);

/// DB 階段：領取到站內信 / 排程做完，回傳領取筆數與待寄的 email、推播（不含寄送）。
async fn tick_db(
    pool: &PgPool,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(usize, Vec<Outbound>, Vec<PushJob>), sqlx::Error> {
    // 1. 領取：租約 6 分鐘（lease_until），須大於寄送佇列排空上限；合併不會動別的 worker 持有租約的列
    let tok = Uuid::new_v4();
    let rows: Vec<PendingNotification> = sqlx::query_as(
        "UPDATE notifications SET attempts = attempts + 1, scheduled_at = now() + interval '6 minutes',
                lease_id = $1, lease_until = now() + interval '6 minutes'
          WHERE id IN (SELECT id FROM notifications WHERE status = 'pending' AND scheduled_at <= now()
                        ORDER BY scheduled_at LIMIT 20 FOR UPDATE SKIP LOCKED)
         RETURNING id, user_id, guest_id, channel::text, kind, payload, attempts, inbox_at IS NOT NULL")
        .bind(tok).fetch_all(pool).await?;
    if rows.is_empty() {
        return Ok((0, Vec::new(), Vec::new()));
    }
    let n = rows.len();
    // 本輪處理過或已併掉的列：不再處理，也不可被後面的列併入（已排寄送的列仍是 pending，併了會寄兩次）
    let mut seen = std::collections::HashSet::new();
    // DB 階段（含站內信）先對整批做完，再併發寄信
    let (mut out, mut pushes) = (Vec::new(), Vec::new());
    for row in rows {
        if !seen.insert(row.0) {
            continue;
        }
        out.extend(handle(pool, now, tok, row, &mut seen, &mut pushes).await?);
    }
    Ok((n, out, pushes))
}

async fn send_all(pool: &PgPool, out: Vec<Outbound>) {
    futures_util::StreamExt::for_each_concurrent(
        futures_util::stream::iter(out),
        SEND_CONCURRENCY,
        |o| async move {
            if let Err(e) = deliver(pool, o).await {
                tracing::warn!(error = %e, "notify deliver");
            }
        },
    )
    .await;
}

async fn push_all(pool: &PgPool, pushes: Vec<PushJob>) {
    futures_util::StreamExt::for_each_concurrent(
        futures_util::stream::iter(pushes),
        SEND_CONCURRENCY,
        |(_, u, title, path)| async move {
            crate::push::deliver(pool, u, &title, &path).await;
        },
    )
    .await;
}

async fn handle(
    pool: &PgPool,
    now: chrono::DateTime<chrono::Utc>,
    tok: Uuid,
    (id, uid, gid, channel, kind, mut payload, attempts, has_inbox): PendingNotification,
    seen: &mut std::collections::HashSet<Uuid>,
    pushes: &mut Vec<PushJob>,
) -> Result<Option<Outbound>, sqlx::Error> {
    macro_rules! done {
        ($st:expr, $err:expr) => {{
            // 主列因重驗取消：先前併入它的成員沒有人會寄，放回 pending 由各自重驗。
            // 只是 email 不寄（靜音 / 沒有信箱）時不放回：主列的站內信已涵蓋成員，放回會重複
            if $st == "cancelled"
                && !matches!($err, "muted" | "no email recipient")
                && payload["more_items"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            {
                sqlx::query(
                    "UPDATE notifications SET status = 'pending', sent_at = NULL, last_error = NULL, scheduled_at = now()
                      WHERE last_error = 'bundled:' || $1::text AND status = 'sent' AND kind = $2
                        AND user_id IS NOT DISTINCT FROM $3 AND guest_id IS NOT DISTINCT FROM $4")
                .bind(id).bind(&kind).bind(uid).bind(gid).execute(pool).await?;
            }
            set_status(pool, id, $st, $err).await?;
            return Ok(None);
        }};
    }
    let cfg = crate::config::get();
    let cat = category(&kind);
    // email 要延後的時間（見步驟 9）：安靜時段，或連續操作的合併窗口。站內信不等；此時不合併，否則被併掉的列就沒有自己的站內信
    let tier = email_tier(&kind);
    let in_app_only = uid.is_some()
        && (tier == EmailTier::InAppOnly
            || (kind == "auth.new_device" && payload["method"] == "otp"));
    let mut hold = if tier == EmailTier::Immediate {
        None
    } else {
        quiet_until(now)
    };
    // 購買期限早於 09:00：等到天亮就來不及了，立刻寄
    if kind == "claim.purchase_reminder" {
        let due = payload["expires_at"]
            .as_str()
            .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok());
        if matches!((hold, due), (Some(at), Some(d)) if d <= at) {
            hold = None;
        }
    }
    if hold.is_none()
        && !in_app_only
        && matches!(kind.as_str(), "claim.confirmation" | "claim.item_changed")
    {
        hold = sqlx::query_scalar(
            "SELECT at FROM (
               SELECT GREATEST(n.created_at + make_interval(mins => $2),
                        (SELECT max(o.sent_at) + make_interval(mins => $3) FROM notifications o
                          WHERE o.kind = n.kind AND o.id <> n.id AND o.payload->>'item_id' = n.payload->>'item_id'
                            AND o.user_id IS NOT DISTINCT FROM n.user_id AND o.guest_id IS NOT DISTINCT FROM n.guest_id)) AS at
                 FROM notifications n WHERE n.id = $1) t
              WHERE at > now()")
            .bind(id).bind(EMAIL_HOLD_MINUTES).bind(ITEM_EMAIL_COOLDOWN_MINUTES).fetch_optional(pool).await?;
    }
    // 會員收件人：帳號已刪除就不處理；同時取語言與偏好（偏好在步驟 7 才套用）
    let user: Option<(String, bool, bool, bool, bool)> =
        match uid {
            Some(u) => {
                let r: Option<(String, bool, bool, bool, bool)> = sqlx::query_as(
                "SELECT locale, COALESCE(notification_prefs->>'email_gifts', 'true') <> 'false',
                        COALESCE(notification_prefs->>'email_social', 'true') <> 'false',
                        COALESCE(notification_prefs->>'inbox_gifts', 'true') <> 'false',
                        COALESCE(notification_prefs->>'inbox_social', 'true') <> 'false'
                   FROM users WHERE id = $1 AND deleted_at IS NULL")
                .bind(u).fetch_optional(pool).await?;
                if r.is_none() {
                    done!("cancelled", "no recipient");
                }
                r
            }
            None => None,
        };
    if kind == "claim.receipt_received" {
        let active: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM receipts WHERE id=($1->>'receipt_id')::uuid AND voided_at IS NULL)")
            .bind(&payload).fetch_one(pool).await?;
        if !active {
            done!("cancelled", "receipt voided");
        }
    }
    // 3. 寄前重驗
    if kind == "claim.purchase_reminder" {
        // 寄送當下：認領仍待購且期限沒變才寄；清單已結束（Q14）時改用不提「延長」的文案
        let ended: Option<bool> = sqlx::query_scalar(
            "SELECT w.status IN ('closed', 'archived') OR (w.closes_at IS NOT NULL AND w.closes_at <= now())
               FROM claims c JOIN wishlist_items i ON i.id = c.item_id JOIN wishlists w ON w.id = i.wishlist_id
              WHERE c.id = ($1->>'claim_id')::uuid AND c.status = 'reserved' AND c.expires_at = ($1->>'expires_at')::timestamptz")
            .bind(&payload).fetch_optional(pool).await?;
        let Some(ended) = ended else {
            done!("cancelled", "claim no longer due");
        };
        if ended {
            payload["ended"] = Value::Bool(true);
        }
    } else if kind == "claim.confirmation" {
        // email 延後期間認領已取消 / 釋出就不寄
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM claims WHERE id = ($1->>'claim_id')::uuid AND status IN ('reserved', 'purchased'))")
            .bind(&payload).fetch_one(pool).await?;
        if !ok {
            done!("cancelled", "claim no longer active");
        }
    } else if kind == "friend.request" {
        // 申請可能已被撤回 / 接受 / 拒絕，或寄件人已刪除帳號：不寄
        let from_name: Option<String> = sqlx::query_scalar(
            "SELECT o.display_name FROM friend_requests r JOIN users o ON o.id = r.from_user AND o.deleted_at IS NULL
              WHERE r.id = ($1->>'request_id')::uuid")
            .bind(&payload).fetch_optional(pool).await?;
        let Some(from_name) = from_name else {
            done!("cancelled", "friend request no longer pending");
        };
        payload["from_name"] = Value::String(from_name);
    } else if kind == "friend.accepted" {
        let from_name: Option<String> = sqlx::query_scalar(
            "SELECT display_name FROM users WHERE id = ($1->>'from_user')::uuid AND deleted_at IS NULL")
            .bind(&payload).fetch_optional(pool).await?;
        let Some(from_name) = from_name else {
            done!("cancelled", "friend no longer exists");
        };
        payload["from_name"] = Value::String(from_name);
    } else if kind == "birthday.friend" {
        // 寄前重驗（D65）：清單仍開著生日通知且仍看得到、壽星生日仍公開給好友、日期沒改、收件人仍是好友（selected 仍在名單）。偏好於步驟 7 靜音
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT o.display_name, w.slug::text FROM wishlists w
               JOIN users o ON o.id = w.owner_id AND o.deleted_at IS NULL AND o.blocked_at IS NULL
                            AND o.birthday = $1->>'birthday' AND o.birthday_visibility::text <> 'private'
               JOIN users r ON r.id = $2 AND r.deleted_at IS NULL AND r.blocked_at IS NULL
              WHERE w.id = ($1->>'wishlist_id')::uuid AND w.owner_id = ($1->>'owner_id')::uuid
                AND w.birthday_notify AND w.deleted_at IS NULL AND w.status = 'active' AND w.moderation_status = 'ok'
                AND w.visibility::text <> 'private'
                AND EXISTS (SELECT 1 FROM friendships f WHERE f.user_a = LEAST(r.id, o.id) AND f.user_b = GREATEST(r.id, o.id))
                AND (w.visibility::text <> 'selected' OR EXISTS (SELECT 1 FROM close_friends c WHERE c.owner_id = w.owner_id AND c.friend_id = r.id))")
            .bind(&payload).bind(uid).fetch_optional(pool).await?;
        let Some((owner_name, slug)) = row else {
            done!("cancelled", "birthday list no longer visible");
        };
        payload["owner_name"] = owner_name.into();
        payload["slug"] = slug.into();
    } else if kind == "profile.date_soon" {
        // 寄前重驗：日子仍在、不是 private、收件人仍看得到（好友 / 摯友）且沒有封鎖
        let row: Option<(String, Option<String>, String, String)> = sqlx::query_as(
            "SELECT o.display_name, o.handle, d.title, d.month_day FROM user_dates d
               JOIN users o ON o.id = d.user_id AND o.deleted_at IS NULL AND o.blocked_at IS NULL
               JOIN users r ON r.id = $2 AND r.deleted_at IS NULL AND r.blocked_at IS NULL
              WHERE d.id = ($1->>'date_id')::uuid AND d.user_id = ($1->>'owner_id')::uuid AND d.visibility <> 'private'
                AND EXISTS (SELECT 1 FROM friendships f WHERE f.user_a = LEAST(r.id, o.id) AND f.user_b = GREATEST(r.id, o.id))
                AND NOT EXISTS (SELECT 1 FROM user_blocks k WHERE (k.blocker_id = r.id AND k.blocked_id = o.id) OR (k.blocker_id = o.id AND k.blocked_id = r.id))
                AND (d.visibility <> 'close' OR EXISTS (SELECT 1 FROM close_friends c WHERE c.owner_id = o.id AND c.friend_id = r.id))")
            .bind(&payload).bind(uid).fetch_optional(pool).await?;
        let Some((owner_name, handle, title, md)) = row else {
            done!("cancelled", "profile date no longer visible");
        };
        payload["owner_name"] = owner_name.into();
        payload["handle"] = handle.into();
        payload["title"] = title.into();
        payload["month_day"] = md.into();
    } else if kind == "birthday.nudge" {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM users u WHERE u.id = $1 AND u.deleted_at IS NULL AND u.birthday IS NOT NULL AND u.birthday_visibility::text <> 'private'
                              AND NOT EXISTS (SELECT 1 FROM wishlists w WHERE w.owner_id = u.id AND w.birthday_notify AND w.deleted_at IS NULL AND w.status = 'active'))")
            .bind(uid).fetch_one(pool).await?;
        if !ok {
            done!("cancelled", "birthday nudge no longer wanted");
        }
    } else if kind == "claim.item_changed" {
        // email 延後期間取消 / 撤回 / 轉投 / 品項被刪的就不寄
        let still: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM claims WHERE item_id = ($1->>'item_id')::uuid AND status IN ('reserved', 'purchased')
                              AND (user_id = $2 OR guest_id = $3))
                 OR EXISTS (SELECT 1 FROM contributions WHERE item_id = ($1->>'item_id')::uuid AND status = 'pledged' AND user_id = $2)")
            .bind(&payload).bind(uid).bind(gid).fetch_one(pool).await?;
        if !still {
            done!("cancelled", "no longer supporting item");
        }
    }
    // 4. 驚喜把關：受贈者端通知在驚喜鎖定中一律不寄、不進站內信
    if kind.starts_with("owner.")
        || matches!(
            kind.as_str(),
            "claim.cancelled_by_donor" | "item.reopened" | "event.summary"
        )
    {
        let locked: Option<bool> = sqlx::query_scalar(
            "SELECT surprise_locked(surprise_mode, event_date) FROM wishlists WHERE id = ($1->>'wishlist_id')::uuid")
            .bind(&payload).fetch_optional(pool).await?;
        if locked == Some(true) {
            done!("cancelled", "surprise locked");
        }
    }
    // 5. 合併：同收件人短時間內的同類通知併成一封，其餘標為 sent（last_error 記主列 id）
    // 只併「站內狀態相同」的列：第一輪併還沒進站內的，隔天 09:00 的第二輪併已進站內的，email 仍合成一封
    let inbox_on = match &user {
        Some((_, _, _, ig, is_)) => {
            cat == Category::Account
                || (cat == Category::Gifts && *ig)
                || (cat == Category::Social && *is_)
        }
        None => false,
    };
    // 品項變更每次都要有自己的站內通知：還沒進站內的列不能被併掉
    let keep_each = kind == "claim.item_changed" && inbox_on && !has_inbox;
    if hold.is_none()
        && !in_app_only
        && !keep_each
        && matches!(
            kind.as_str(),
            "claim.confirmation"
                | "claim.purchase_reminder"
                | "claim.expired"
                | "item.reopened"
                | "claim.item_changed"
        )
    {
        let merged: Vec<(Uuid, Option<String>)> = sqlx::query_as(
            "WITH m AS (
               SELECT n.id, i.title FROM notifications n
                 LEFT JOIN wishlist_items i ON i.id = (n.payload->>'item_id')::uuid
                WHERE n.user_id IS NOT DISTINCT FROM $1 AND n.guest_id IS NOT DISTINCT FROM $2
                  AND n.kind = $3 AND n.status = 'pending' AND n.id <> $4 AND (n.inbox_at IS NOT NULL) = $5
                  AND (n.kind <> 'claim.item_changed' OR n.payload->>'item_id' = $6)
                  AND n.scheduled_at <= now() + interval '6 hours'
                  AND (n.lease_until IS NULL OR n.lease_until <= now() OR n.lease_id = $7)
                  AND NOT (n.id = ANY($8))
                  AND CASE n.kind
                        WHEN 'claim.purchase_reminder' THEN EXISTS (
                          SELECT 1 FROM claims c WHERE c.id = (n.payload->>'claim_id')::uuid
                             AND c.status = 'reserved' AND c.expires_at = (n.payload->>'expires_at')::timestamptz)
                        WHEN 'claim.confirmation' THEN EXISTS (
                          SELECT 1 FROM claims c WHERE c.id = (n.payload->>'claim_id')::uuid AND c.status IN ('reserved', 'purchased'))
                        WHEN 'item.reopened' THEN NOT EXISTS (
                          SELECT 1 FROM wishlists w WHERE w.id = (n.payload->>'wishlist_id')::uuid AND surprise_locked(w.surprise_mode, w.event_date))
                        ELSE true END),
             u AS (
               UPDATE notifications SET status = 'sent', sent_at = now(), last_error = 'bundled:' || $4::text
                 FROM m WHERE notifications.id = m.id RETURNING notifications.id)
             SELECT m.id, m.title FROM m JOIN u ON u.id = m.id")
            .bind(uid).bind(gid).bind(&kind).bind(id).bind(has_inbox).bind(payload["item_id"].as_str()).bind(tok)
            .bind(seen.iter().copied().collect::<Vec<Uuid>>()).fetch_all(pool).await?;
        seen.extend(merged.iter().map(|(i, _)| *i));
        // 品項變更併的是同一品項，不需要「共 N 件」
        if !merged.is_empty() && kind != "claim.item_changed" {
            // 寫回 DB：被併入的列已標 sent，主列重試時要靠這份清單；重試時可能再併入新列，所以累加
            let mut items: Vec<Value> = payload
                .get("more_items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            items.extend(
                merged
                    .iter()
                    .filter_map(|(_, t)| t.clone())
                    .map(Value::String),
            );
            sqlx::query("UPDATE notifications SET payload = jsonb_set(payload, '{more_items}', $2) WHERE id = $1")
                .bind(id).bind(Value::Array(items.clone())).execute(pool).await?;
            payload["more_items"] = items.into();
        }
    }
    // 6. render
    let title: String = match payload
        .get("wishlist_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
    {
        Some(w) => sqlx::query_scalar("SELECT title FROM wishlists WHERE id = $1")
            .bind(w)
            .fetch_optional(pool)
            .await?
            .unwrap_or_default(),
        None => String::new(),
    };
    // 眾籌通知：寄信時才查品項名稱（品項可能已被刪除，仍保留列）
    if let Some(it) = payload
        .get("item_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
    {
        let t: Option<String> =
            sqlx::query_scalar("SELECT title FROM wishlist_items WHERE id = $1")
                .bind(it)
                .fetch_optional(pool)
                .await?;
        if let Some(t) = t {
            payload["item_title"] = t.into();
        }
    }
    // 退訂連結：Gifts → 'c'、Social → 'b'（會員）；訪客 'g'；Account 不附
    let api = cfg.api_base_url.trim_end_matches('/').to_string();
    let unsub = match (uid, gid, cat) {
        (Some(u), _, Category::Gifts) => Some(crate::account::unsub_token('c', u)),
        (Some(u), _, Category::Social) => Some(crate::account::unsub_token('b', u)),
        (None, Some(g), _) => Some(crate::account::unsub_token('g', g)),
        _ => None,
    };
    if let Some(t) = unsub {
        payload["unsubscribe_url"] = format!("{api}/api/v1/unsubscribe?token={t}").into();
    }
    let lang = match &user {
        Some((locale, ..)) => Lang::parse(locale),
        None => Lang::parse(
            payload
                .get("locale")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
    };
    let (subject, body) = render_lang(lang, &kind, &title, &payload);
    // 7. 站內信（不受安靜時段影響）：領取時已有就凍結不動；Account 類不看偏好
    let inbox_title = subject
        .strip_prefix("【Wishly】")
        .or_else(|| subject.strip_prefix("[Wishly] "))
        .unwrap_or(&subject);
    if let (Some(u), true, false) = (uid, inbox_on, has_inbox) {
        sqlx::query("UPDATE notifications SET inbox_at = now(), inbox_title = $2, inbox_link = $3, inbox_body = $4, inbox_category = $5 WHERE id = $1 AND inbox_at IS NULL")
            .bind(id).bind(inbox_title).bind(inbox_link(&kind, &payload)).bind(inbox_body(&body)).bind(cat.as_str())
            .execute(pool).await?;
        let _ = crate::dashboard::notify(pool, u).await; // 訊號只是提示，失敗由前端重連 / 重整補上
    }
    if in_app_only {
        done!("cancelled", "in-app only");
    }
    // email 與推播延後（安靜時段到 09:00、連續操作的合併窗口），不算一次嘗試
    if let Some(at) = hold {
        sqlx::query(
            "UPDATE notifications SET scheduled_at = $2, attempts = attempts - 1 WHERE id = $1",
        )
        .bind(id)
        .bind(at)
        .execute(pool)
        .await?;
        return Ok(None);
    }
    // 推播：時機與合併都跟 email 一樣，但不受 email 開關影響；關了站內就不推。attempts 為 1 才推，email 重試不重複推
    if let (Some(u), true, 1) = (uid, inbox_on, attempts) {
        pushes.push((id, u, inbox_title.to_string(), inbox_link(&kind, &payload)));
    }
    // 標 sent（不是 cancelled）：品項修改的 1 小時冷卻看同類的 sent_at
    if uid.is_some() && tier == EmailTier::PushOnly {
        sqlx::query("UPDATE notifications SET status = 'sent', sent_at = now(), last_error = 'push only' WHERE id = $1")
            .bind(id).execute(pool).await?;
        return Ok(None);
    }
    // 偏好：關閉的類別只靜音 email
    if let Some((_, gifts, social, ..)) = &user {
        if (cat == Category::Gifts && !gifts) || (cat == Category::Social && !social) {
            done!("cancelled", "muted");
        }
    }
    // 8. 寄送
    let security = matches!(
        kind.as_str(),
        "auth.identity_linked"
            | "auth.identity_unlinked"
            | "auth.password_changed"
            | "auth.mfa_reset"
            | "auth.mfa_enabled"
            | "auth.recovery_regenerated"
    );
    let to: Option<String> = if channel != "email" {
        None
    } else if let Some(u) = uid {
        sqlx::query_scalar("SELECT CASE WHEN $2 THEN $3 ELSE email END FROM users WHERE id = $1 AND deleted_at IS NULL")
            .bind(u).bind(security).bind(payload.get("to").and_then(Value::as_str)).fetch_optional(pool).await?.flatten()
    } else if let Some(g) = gid {
        sqlx::query_scalar("SELECT email FROM guests WHERE id = $1 AND deleted_at IS NULL")
            .bind(g)
            .fetch_optional(pool)
            .await?
            .flatten()
    } else {
        payload.get("to").and_then(Value::as_str).map(String::from)
    };
    let Some(to) = to else {
        done!("cancelled", "no email recipient");
    };
    if to.parse::<lettre::Address>().is_err() {
        done!("failed", "bad address");
    }
    Ok(Some(Outbound {
        id,
        kind,
        to,
        subject,
        body,
        attempts,
    }))
}

async fn deliver(pool: &PgPool, o: Outbound) -> Result<(), sqlx::Error> {
    let Outbound {
        id,
        kind,
        to,
        subject,
        body,
        attempts,
    } = o;
    match send_mail(crate::config::get(), &to, &subject, &body).await {
        Ok(()) => {
            sqlx::query("UPDATE notifications SET status = 'sent', sent_at = now(), last_error = NULL WHERE id = $1").bind(id).execute(pool).await?;
        }
        Err(e) if attempts >= MAX_ATTEMPTS => {
            tracing::error!(notification = %id, kind = %kind, error = %e, "notification failed permanently");
            set_status(pool, id, "failed", &e).await?;
        }
        Err(e) => {
            sqlx::query("UPDATE notifications SET last_error = $2, scheduled_at = now() + make_interval(secs => $3) WHERE id = $1")
                .bind(id).bind(&e).bind(backoff(attempts).as_secs_f64()).execute(pool).await?;
        }
    }
    Ok(())
}

/// 台北時間字串（含「（台北時間）」）；沒有時間就寫「期限」
fn at_str(l: Lang, at: Option<String>) -> String {
    match at {
        Some(a) => l.pick(
            format!("{a}（台北時間）"),
            format!("{a} (Taipei time)"),
            format!("{a} (giờ Đài Bắc)"),
            format!("{a} (waktu Taipei)"),
        ),
        None => l.pick(
            "期限".into(),
            "the deadline".into(),
            "hạn chót".into(),
            "batas waktu".into(),
        ),
    }
}

/// 信件語言。DB `users.locale` 與 Accept-Language 都以 zh-TW / zh-CN / en / vi / id 為準，其他值一律退回繁中。
/// `users.locale` 只在開戶（auth.rs）與設定頁 PATCH /me 寫入，介面語言不同步過來。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Lang {
    #[default]
    Zh,
    /// 簡體：由繁中文案執行期轉換（zhconv，大陸用詞），不另存字串
    Hans,
    En,
    Vi,
    Id,
}

impl Lang {
    pub fn parse(tag: &str) -> Lang {
        let t = tag.trim().to_ascii_lowercase();
        if t.starts_with("en") {
            Lang::En
        } else if t.starts_with("vi") {
            Lang::Vi
        } else if t.starts_with("id") || t == "in" || t.starts_with("in-") {
            // "in" 是 Indonesian 的舊 ISO 639-1 代碼
            Lang::Id
        } else if matches!(t.as_str(), "zh-cn" | "zh-sg" | "zh-my") || t.starts_with("zh-hans") {
            Lang::Hans
        } else {
            Lang::Zh
        }
    }
    /// 繁中 → 簡中（大陸用詞）
    pub fn to_hans(zh: &str) -> String {
        // zhconv 的 ZhCN 詞表不含這幾個常見用語，先在繁中端換成大陸慣用詞再轉字
        const TERMS: [(&str, &str); 4] = [
            ("登入", "登錄"),
            ("設定", "設置"),
            ("裝置", "設備"),
            ("信箱", "郵箱"),
        ];
        let mut t = zh.to_string();
        for (a, b) in TERMS {
            t = t.replace(a, b);
        }
        zhconv::zhconv(&t, zhconv::Variant::ZhCN)
    }
    /// 寫進 users.locale 的值
    pub fn code(self) -> &'static str {
        match self {
            Lang::Zh => "zh-TW",
            Lang::Hans => "zh-CN",
            Lang::En => "en",
            Lang::Vi => "vi",
            Lang::Id => "id",
        }
    }
    fn pick(self, zh: String, en: String, vi: String, id: String) -> String {
        match self {
            Lang::Zh => zh,
            // Hans 由 render_lang 在填入原值前後統一轉換（保護使用者原文），不會走到這裡
            Lang::Hans => zh,
            Lang::En => en,
            Lang::Vi => vi,
            Lang::Id => id,
        }
    }
}

tokio::task_local! {
    /// 目前請求的語言（由 lib.rs 的 middleware 依 Accept-Language 設定），OTP 信等匿名寄信用
    pub static REQUEST_LANG: Lang;
}

pub fn request_lang() -> Lang {
    REQUEST_LANG.try_with(|l| *l).unwrap_or_default()
}

/// 純函式：(主旨, 內文)，繁中。刻意只用數量，不帶品項 / 捐助者。
pub fn render(kind: &str, title: &str, payload: &Value) -> (String, String) {
    render_lang(Lang::Zh, kind, title, payload)
}

/// payload 的 RFC 3339 時間轉台北時間字串
fn taipei(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok())
        .map(|t| {
            (t + chrono::Duration::hours(8))
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
}

fn collect_strs(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|x| collect_strs(x, out)),
        Value::Object(o) => o.values().for_each(|x| collect_strs(x, out)),
        _ => {}
    }
}

/// 繁中 → 簡中，但 title / payload 的使用者原文（許可字號、清單標題、組織名…）原樣保留
fn to_hans_protected(text: &str, vals: &[String]) -> String {
    let mut t = text.to_string();
    for (i, v) in vals.iter().enumerate() {
        t = t.replace(v.as_str(), &format!("\u{E000}{i}\u{E001}"));
    }
    let mut t = Lang::to_hans(&t);
    for (i, v) in vals.iter().enumerate() {
        t = t.replace(&format!("\u{E000}{i}\u{E001}"), v);
    }
    t
}

pub fn render_lang(lang: Lang, kind: &str, title: &str, payload: &Value) -> (String, String) {
    if lang != Lang::Hans {
        return render_inner(lang, kind, title, payload);
    }
    let (s, b) = render_inner(Lang::Zh, kind, title, payload);
    let mut vals = vec![title.to_string()];
    collect_strs(payload, &mut vals);
    // 純 ASCII 不受轉換影響，且不保護才不會比對到佔位符裡的數字（例 "12"）
    // shortcut: 長度 < 2 的值不保護、會被轉換，若出現單字使用者內容被改的回報再處理
    vals.retain(|v| v.chars().count() >= 2 && !v.is_ascii());
    vals.sort_by(|a, b| b.chars().count().cmp(&a.chars().count()).then(a.cmp(b)));
    vals.dedup();
    (to_hans_protected(&s, &vals), to_hans_protected(&b, &vals))
}

fn render_inner(lang: Lang, kind: &str, title: &str, payload: &Value) -> (String, String) {
    let l = lang;
    let app = crate::config::get().app_url.clone();
    if kind == "auth.password_changed" {
        return (
            l.pick("【Wishly】密碼已變更".into(), "[Wishly] Your password was changed".into(), "[Wishly] Mật khẩu đã được thay đổi".into(), "[Wishly] Kata sandi kamu sudah diubah".into()),
            l.pick(
                format!("你的帳號 Email 登入密碼剛剛已變更，其他裝置已登出。\n若非本人操作，請立即使用「忘記密碼」重設。\n帳號設定：{app}/settings\n這是帳號安全通知。"),
                format!("The password for your account's email login was just changed, and your other devices have been signed out.\nIf this wasn't you, reset it right away with \"Forgot password\".\nAccount settings: {app}/settings\nThis is an account security notice."),
                format!("Mật khẩu đăng nhập bằng email của tài khoản bạn vừa được thay đổi, các thiết bị khác đã bị đăng xuất.\nNếu không phải bạn thực hiện, hãy đặt lại ngay bằng \"Quên mật khẩu\".\nCài đặt tài khoản: {app}/settings\nĐây là thông báo bảo mật tài khoản."),
                format!("Kata sandi login email akun kamu baru saja diubah, dan perangkat lain sudah dikeluarkan.\nKalau bukan kamu yang melakukannya, segera atur ulang lewat \"Lupa kata sandi\".\nPengaturan akun: {app}/settings\nIni adalah pemberitahuan keamanan akun."),
            ),
        );
    }
    if kind == "auth.new_device" {
        return (
            l.pick("【Wishly】你的帳號在新裝置登入".into(), "[Wishly] New device sign-in to your account".into(), "[Wishly] Tài khoản của bạn vừa đăng nhập trên thiết bị mới".into(), "[Wishly] Akunmu masuk dari perangkat baru".into()),
            l.pick(
                format!("你的帳號剛剛在新的裝置或瀏覽器登入。\n如果是你本人，可以忽略這則通知。如果不是，請到帳號設定登出該裝置，並立即檢查你的信箱安全。\n帳號設定：{app}/settings\n這是帳號安全通知。"),
                format!("Your account was just signed in on a new device or browser.\nIf this was you, you can ignore this notice. If it wasn't, sign that device out in your account settings and check your email account's security right away.\nAccount settings: {app}/settings\nThis is an account security notice."),
                format!("Tài khoản của bạn vừa được đăng nhập trên một thiết bị hoặc trình duyệt mới.\nNếu đó là bạn, có thể bỏ qua thông báo này. Nếu không, hãy vào cài đặt tài khoản để đăng xuất thiết bị đó và kiểm tra ngay độ an toàn của hộp thư.\nCài đặt tài khoản: {app}/settings\nĐây là thông báo bảo mật tài khoản."),
                format!("Akunmu baru saja masuk dari perangkat atau browser baru.\nKalau itu kamu, abaikan saja pemberitahuan ini. Kalau bukan, keluarkan perangkat itu di pengaturan akun dan segera periksa keamanan email kamu.\nPengaturan akun: {app}/settings\nIni adalah pemberitahuan keamanan akun."),
            ),
        );
    }
    if kind == "auth.mfa_reset" {
        return (
            l.pick("【Wishly】兩步驟驗證已被重設".into(), "[Wishly] Your two-step verification was reset".into(), "[Wishly] Xác minh hai bước của bạn đã bị đặt lại".into(), "[Wishly] Verifikasi dua langkah kamu diatur ulang".into()),
            l.pick(
                format!("另一位營運人員剛剛重設了你的兩步驟驗證，你的所有裝置都已登出；下次進後台要重新設定驗證器。\n若你沒有提出這個要求，請立即聯絡其他營運人員並檢查稽核紀錄。\n後台：{app}/admin\n這是帳號安全通知。"),
                format!("Another staff member just reset your two-step verification, and all your devices have been signed out. You'll set up an authenticator again next time you open the console.\nIf you didn't ask for this, contact other staff right away and check the audit log.\nConsole: {app}/admin\nThis is an account security notice."),
                format!("Một nhân viên vận hành khác vừa đặt lại xác minh hai bước của bạn, mọi thiết bị đã bị đăng xuất. Lần tới vào trang quản trị bạn cần thiết lập lại ứng dụng xác thực.\nNếu bạn không yêu cầu việc này, hãy liên hệ ngay nhân viên khác và kiểm tra nhật ký kiểm toán.\nTrang quản trị: {app}/admin\nĐây là thông báo bảo mật tài khoản."),
                format!("Staf lain baru saja mengatur ulang verifikasi dua langkah kamu, dan semua perangkat kamu sudah dikeluarkan. Saat membuka konsol berikutnya, kamu perlu menyiapkan aplikasi autentikator lagi.\nKalau kamu tidak memintanya, segera hubungi staf lain dan periksa log audit.\nKonsol: {app}/admin\nIni adalah pemberitahuan keamanan akun."),
            ),
        );
    }
    if kind == "org.invite" {
        let (org, url) = (
            payload["org_display_name"].as_str().unwrap_or(""),
            payload["url"].as_str().unwrap_or(&app),
        );
        return (
            l.pick(format!("【Wishly】邀請你加入「{org}」"), format!("[Wishly] You're invited to join \"{org}\""), format!("[Wishly] Bạn được mời tham gia \"{org}\""), format!("[Wishly] Kamu diundang bergabung dengan \"{org}\"")),
            l.pick(
                format!("「{org}」邀請你加入組織。\n請用此 Email 登入或註冊後接受邀請（7 天內有效）：{url}\n"),
                format!("\"{org}\" has invited you to join the organization.\nSign in or sign up with this email and accept within 7 days: {url}\n"),
                format!("\"{org}\" mời bạn tham gia tổ chức.\nHãy đăng nhập hoặc đăng ký bằng email này và chấp nhận trong 7 ngày: {url}\n"),
                format!("\"{org}\" mengundangmu bergabung dengan organisasi.\nMasuk atau daftar dengan email ini dan terima dalam 7 hari: {url}\n"),
            ),
        );
    }
    if matches!(kind, "auth.identity_linked" | "auth.identity_unlinked") {
        let linked = kind == "auth.identity_linked";
        let provider = match payload["provider"].as_str() {
            Some("google") => "Google".to_string(),
            Some("line") => "LINE".to_string(),
            Some("email") => "Email".to_string(),
            _ => l.pick(
                "第三方".into(),
                "third-party".into(),
                "bên thứ ba".into(),
                "pihak ketiga".into(),
            ),
        };
        let action_zh = if linked { "新增" } else { "解除" };
        let action_en = if linked { "added" } else { "removed" };
        let action_vi = if linked { "thêm" } else { "gỡ" };
        let action_id = if linked { "ditambahkan" } else { "dihapus" };
        return (
            l.pick("【Wishly】登入方式已變更".into(), "[Wishly] Sign-in method changed".into(), "[Wishly] Phương thức đăng nhập đã thay đổi".into(), "[Wishly] Metode masuk diubah".into()),
            l.pick(
                format!("你的帳號已{action_zh} {provider} 登入方式。\n若非本人操作，請立即檢查帳號設定及重設密碼。\n帳號設定：{app}/settings\n這是帳號安全通知。"),
                format!("The {provider} sign-in method was {action_en} on your account.\nIf this wasn't you, check your account settings and reset your password right away.\nAccount settings: {app}/settings\nThis is an account security notice."),
                format!("Phương thức đăng nhập {provider} đã được {action_vi} cho tài khoản của bạn.\nNếu không phải bạn thực hiện, hãy kiểm tra cài đặt tài khoản và đặt lại mật khẩu ngay.\nCài đặt tài khoản: {app}/settings\nĐây là thông báo bảo mật tài khoản."),
                format!("Metode masuk {provider} sudah {action_id} di akun kamu.\nKalau bukan kamu yang melakukannya, segera periksa pengaturan akun dan atur ulang kata sandi.\nPengaturan akun: {app}/settings\nIni adalah pemberitahuan keamanan akun."),
            ),
        );
    }
    if kind == "org.permit_revoked" {
        let name = payload["display_name"].as_str().unwrap_or("");
        let no = payload["permit_no"].as_str().unwrap_or("");
        let note = payload["note"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or("-");
        let url = format!(
            "{app}/orgs/{}#permits",
            payload["org_id"].as_str().unwrap_or("")
        );
        return (
            l.pick(format!("【Wishly】勸募許可 {no} 已撤銷"), format!("[Wishly] Fundraising permit {no} revoked"), format!("[Wishly] Giấy phép gây quỹ {no} đã bị thu hồi"), format!("[Wishly] Izin penggalangan dana {no} dicabut")),
            l.pick(
                format!("組織「{name}」的勸募許可 {no} 已被撤銷，使用此許可的救災據點已暫停。\n請到組織後台的勸募許可區上傳新許可送審，通過後在據點編輯頁換用新許可再恢復。\n備註：{note}\n勸募許可區：{url}\n"),
                format!("The fundraising permit {no} of \"{name}\" has been revoked, and relief sites using it are paused.\nIn your organization dashboard, upload a new permit in the Fundraising permits section; once approved, switch your sites to the new permit on each site's edit page and resume them.\nNote: {note}\nPermits section: {url}\n"),
                format!("Giấy phép gây quỹ {no} của \"{name}\" đã bị thu hồi, các điểm cứu trợ dùng giấy phép này đã tạm dừng.\nTrong trang quản trị tổ chức, hãy tải lên giấy phép mới ở mục Giấy phép gây quỹ; sau khi được duyệt, đổi các điểm sang giấy phép mới ở trang chỉnh sửa điểm rồi mở lại.\nGhi chú: {note}\nMục giấy phép: {url}\n"),
                format!("Izin penggalangan dana {no} milik \"{name}\" dicabut, dan lokasi bantuan yang memakainya dijeda.\nDi dasbor organisasi, unggah izin baru di bagian Izin penggalangan dana; setelah disetujui, ganti izin lokasi di halaman edit lokasi lalu lanjutkan.\nCatatan: {note}\nBagian izin: {url}\n"),
            ),
        );
    }
    if kind == "org.permit_rejected" {
        let name = payload["display_name"].as_str().unwrap_or("");
        let no = payload["permit_no"].as_str().unwrap_or("");
        let note = payload["note"].as_str().filter(|n| !n.trim().is_empty());
        let line = |label: &str| note.map(|n| format!("{label}{n}\n")).unwrap_or_default();
        let url = format!("{app}/orgs/{}", payload["org_id"].as_str().unwrap_or(""));
        return (
            l.pick(format!("【Wishly】勸募許可 {no} 未通過審核"), format!("[Wishly] Fundraising permit {no} was not approved"), format!("[Wishly] Giấy phép gây quỹ {no} không được duyệt"), format!("[Wishly] Izin penggalangan dana {no} tidak disetujui")),
            l.pick(
                format!("組織「{name}」送審的勸募許可 {no} 未通過審核。\n{}請確認許可內容後重新上傳送審。\n組織頁面：{url}\n", line("審核備註：")),
                format!("The fundraising permit {no} submitted by \"{name}\" was not approved.\n{}Please check the permit and submit it again.\nOrganization page: {url}\n", line("Review note: ")),
                format!("Giấy phép gây quỹ {no} do \"{name}\" gửi không được duyệt.\n{}Vui lòng kiểm tra giấy phép rồi gửi lại.\nTrang tổ chức: {url}\n", line("Ghi chú xét duyệt: ")),
                format!("Izin penggalangan dana {no} yang diajukan \"{name}\" tidak disetujui.\n{}Periksa izin lalu ajukan kembali.\nHalaman organisasi: {url}\n", line("Catatan peninjauan: ")),
            ),
        );
    }
    if kind == "org.permit_expired" {
        let name = payload["display_name"].as_str().unwrap_or("");
        let no = payload["permit_no"].as_str().unwrap_or("");
        let url = format!(
            "{app}/orgs/{}#permits",
            payload["org_id"].as_str().unwrap_or("")
        );
        return (
            l.pick(format!("【Wishly】勸募許可 {no} 已到期"), format!("[Wishly] Fundraising permit {no} expired"), format!("[Wishly] Giấy phép gây quỹ {no} đã hết hạn"), format!("[Wishly] Izin penggalangan dana {no} kedaluwarsa")),
            l.pick(
                format!("組織「{name}」的勸募許可 {no} 已到期，使用此許可的救災據點已暫停。\n請到組織後台的勸募許可區上傳新許可送審，通過後在據點編輯頁換用新許可再恢復。\n勸募許可區：{url}\n"),
                format!("The fundraising permit {no} of \"{name}\" has expired, and relief sites using it are paused.\nIn your organization dashboard, upload a new permit in the Fundraising permits section; once approved, switch your sites to the new permit on each site's edit page and resume them.\nPermits section: {url}\n"),
                format!("Giấy phép gây quỹ {no} của \"{name}\" đã hết hạn, các điểm cứu trợ dùng giấy phép này đã tạm dừng.\nTrong trang quản trị tổ chức, hãy tải lên giấy phép mới ở mục Giấy phép gây quỹ; sau khi được duyệt, đổi các điểm sang giấy phép mới ở trang chỉnh sửa điểm rồi mở lại.\nMục giấy phép: {url}\n"),
                format!("Izin penggalangan dana {no} milik \"{name}\" kedaluwarsa, dan lokasi bantuan yang memakainya dijeda.\nDi dasbor organisasi, unggah izin baru di bagian Izin penggalangan dana; setelah disetujui, ganti izin lokasi di halaman edit lokasi lalu lanjutkan.\nBagian izin: {url}\n"),
            ),
        );
    }
    if kind == "org.permit_expiring" {
        let name = payload["display_name"].as_str().unwrap_or("");
        let no = payload["permit_no"].as_str().unwrap_or("");
        let to = payload["valid_to"].as_str().unwrap_or("");
        let days = payload["days"].as_i64().unwrap_or(0);
        let url = format!(
            "{app}/orgs/{}#permits",
            payload["org_id"].as_str().unwrap_or("")
        );
        return (
            l.pick(format!("【Wishly】勸募許可 {no} 將於 {days} 天內到期"), format!("[Wishly] Fundraising permit {no} expires within {days} days"), format!("[Wishly] Giấy phép gây quỹ {no} sẽ hết hạn trong {days} ngày"), format!("[Wishly] Izin penggalangan dana {no} kedaluwarsa dalam {days} hari")),
            l.pick(
                format!("組織「{name}」的勸募許可 {no} 將於 {to} 到期，到期後使用此許可的救災據點會自動暫停。\n請到組織後台的勸募許可區上傳新許可送審，通過後在據點編輯頁換用新許可。\n勸募許可區：{url}\n"),
                format!("The fundraising permit {no} of \"{name}\" expires on {to}; relief sites using it will be paused automatically.\nIn your organization dashboard, upload a new permit in the Fundraising permits section; once approved, switch your sites to it on each site's edit page.\nPermits section: {url}\n"),
                format!("Giấy phép gây quỹ {no} của \"{name}\" sẽ hết hạn vào {to}; các điểm cứu trợ dùng giấy phép này sẽ tự động tạm dừng.\nTrong trang quản trị tổ chức, hãy tải lên giấy phép mới ở mục Giấy phép gây quỹ; sau khi được duyệt, đổi các điểm sang giấy phép mới ở trang chỉnh sửa điểm.\nMục giấy phép: {url}\n"),
                format!("Izin penggalangan dana {no} milik \"{name}\" kedaluwarsa pada {to}; lokasi bantuan yang memakainya akan dijeda otomatis.\nDi dasbor organisasi, unggah izin baru di bagian Izin penggalangan dana; setelah disetujui, ganti izin lokasi di halaman edit lokasi.\nBagian izin: {url}\n"),
            ),
        );
    }
    if kind == "org.review" {
        let name = payload["display_name"].as_str().unwrap_or("");
        // 沒有備註（例如直接核准）就不印「審核備註」那一行
        let note = payload["note"].as_str().filter(|n| !n.trim().is_empty());
        let line = |label: &str| note.map(|n| format!("{label}{n}\n")).unwrap_or_default();
        let d = payload["decision"].as_str().unwrap_or("");
        let (zh, en, vi, id) = match d {
            "verified" => (
                "已通過審核",
                "has been approved",
                "đã được duyệt",
                "telah disetujui",
            ),
            "needs_changes" => (
                "需要補件或修正",
                "needs changes",
                "cần bổ sung hoặc chỉnh sửa",
                "perlu perbaikan",
            ),
            _ if payload["revoked"].as_bool() == Some(true) => (
                "驗證已撤銷",
                "verification has been revoked",
                "đã bị thu hồi xác minh",
                "verifikasinya dicabut",
            ),
            _ => (
                "未通過審核",
                "was not approved",
                "không được duyệt",
                "tidak disetujui",
            ),
        };
        return (
            l.pick(format!("【Wishly】組織「{name}」{zh}"), format!("[Wishly] Organization \"{name}\" {en}"), format!("[Wishly] Tổ chức \"{name}\" {vi}"), format!("[Wishly] Organisasi \"{name}\" {id}")),
            l.pick(
                format!("你的組織「{name}」{zh}。\n{}組織申請頁面：{app}/org/apply\n", line("審核備註：")),
                format!("Your organization \"{name}\" {en}.\n{}Organization application: {app}/org/apply\n", line("Review note: ")),
                format!("Tổ chức \"{name}\" của bạn {vi}.\n{}Trang đăng ký tổ chức: {app}/org/apply\n", line("Ghi chú xét duyệt: ")),
                format!("Organisasi \"{name}\" kamu {id}.\n{}Halaman pendaftaran organisasi: {app}/org/apply\n", line("Catatan peninjauan: ")),
            ),
        );
    }
    let base = app;
    let manage = if matches!(kind, "claim.thank_you" | "claim.receipt_received") {
        format!("{base}{}", inbox_link(kind, payload))
    } else {
        format!("{base}/me/claims")
    };
    let dash = format!("{base}/dashboard");
    // item.reopened / wishlist.closing：與站內信同一落點（清單編輯頁，無 wishlist_id 退回儀表板）
    let editor = format!("{base}{}", inbox_link(kind, payload));
    let item = payload
        .get("item_title")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            l.pick(
                "品項".into(),
                "item".into(),
                "món quà".into(),
                "barang".into(),
            )
        });
    let wallet = format!("{base}/me/wallet");
    let (subject, body) = match kind {
        "claim.thank_you" => (
            l.pick(format!("【Wishly】你收到一張《{item}》的謝卡"), format!("[Wishly] A thank-you card for {item}"), format!("[Wishly] Thiệp cảm ơn cho {item}"), format!("[Wishly] Kartu terima kasih untuk {item}")),
            l.pick(format!("《{title}》的受贈者送來一張謝卡。請到「我的送禮」閱讀。\n{manage}"),format!("The recipient of your gift for {title} sent you a card. Read it in My gifts.\n{manage}"),format!("Người nhận quà trong {title} đã gửi thiệp cho bạn. Xem trong Quà của tôi.\n{manage}"),format!("Penerima hadiah untuk {title} mengirimkan kartu. Baca di Hadiah saya.\n{manage}")),
        ),
        "claim.receipt_received" => (
            l.pick(
                format!("【Wishly】《{item}》實收登記更新"), format!("[Wishly] Receipt update for {item}"),
                format!("[Wishly] Cập nhật tiếp nhận {item}"), format!("[Wishly] Pembaruan penerimaan {item}"),
            ),
            l.pick(
                format!("《{title}》已登記你認捐的「{item}」。請到「我的送禮」查看最新實收狀態。\n{manage}"),
                format!("{title} recorded the {item} you pledged. Check My gifts for the latest receipt status.\n{manage}"),
                format!("{title} đã ghi nhận món {item} bạn đóng góp. Xem trạng thái tiếp nhận mới nhất trong Quà của tôi.\n{manage}"),
                format!("{title} telah mencatat {item} yang kamu sumbangkan. Lihat status penerimaan terbaru di Hadiah saya.\n{manage}"),
            ),
        ),
        "crowdfund.funded" => (
            l.pick(format!("【Wishly】《{item}》集資達標了"), format!("[Wishly] \"{item}\" has reached its goal"), format!("[Wishly] \"{item}\" đã đạt mục tiêu góp quà"), format!("[Wishly] Patungan \"{item}\" sudah mencapai target")),
            l.pick(
                format!("你支持的「{item}」（清單《{title}》）已集資達標，營運團隊會開始代購。\n查看我的點數與贊助：{wallet}\n"),
                format!("\"{item}\" (list \"{title}\"), which you backed, has reached its goal. Our team will start purchasing it.\nView my points and contributions: {wallet}\n"),
                format!("\"{item}\" (danh sách \"{title}\") mà bạn ủng hộ đã đạt mục tiêu, đội ngũ của chúng tôi sẽ bắt đầu mua hộ.\nXem điểm và các khoản tài trợ của tôi: {wallet}\n"),
                format!("\"{item}\" (wishlist \"{title}\") yang kamu dukung sudah mencapai target. Tim kami akan mulai membelikannya.\nLihat poin dan patunganku: {wallet}\n"),
            ),
        ),
        "order.shipped" => (
            l.pick(format!("【Wishly】《{item}》已出貨"), format!("[Wishly] \"{item}\" has shipped"), format!("[Wishly] \"{item}\" đã được gửi đi"), format!("[Wishly] \"{item}\" sudah dikirim")),
            l.pick(
                format!("你支持的「{item}」（清單《{title}》）已出貨。\n查看我的點數與贊助：{wallet}\n"),
                format!("\"{item}\" (list \"{title}\"), which you backed, has shipped.\nView my points and contributions: {wallet}\n"),
                format!("\"{item}\" (danh sách \"{title}\") mà bạn ủng hộ đã được gửi đi.\nXem điểm và các khoản tài trợ của tôi: {wallet}\n"),
                format!("\"{item}\" (wishlist \"{title}\") yang kamu dukung sudah dikirim.\nLihat poin dan patunganku: {wallet}\n"),
            ),
        ),
        "order.delivered" => (
            l.pick(format!("【Wishly】《{item}》已送達"), format!("[Wishly] \"{item}\" has been delivered"), format!("[Wishly] \"{item}\" đã được giao"), format!("[Wishly] \"{item}\" sudah sampai")),
            l.pick(
                format!("你支持的「{item}」（清單《{title}》）已送達受贈者，謝謝你的心意。\n查看我的點數與贊助：{wallet}\n"),
                format!("\"{item}\" (list \"{title}\"), which you backed, has been delivered to the recipient. Thank you for your kindness.\nView my points and contributions: {wallet}\n"),
                format!("\"{item}\" (danh sách \"{title}\") mà bạn ủng hộ đã được giao đến người nhận. Cảm ơn tấm lòng của bạn.\nXem điểm và các khoản tài trợ của tôi: {wallet}\n"),
                format!("\"{item}\" (wishlist \"{title}\") yang kamu dukung sudah sampai ke penerima. Terima kasih atas niat baikmu.\nLihat poin dan patunganku: {wallet}\n"),
            ),
        ),
        "order.failed" => (
            l.pick(format!("【Wishly】《{item}》代購未成功，點數已退回"), format!("[Wishly] \"{item}\" could not be purchased; points refunded"), format!("[Wishly] Không mua được \"{item}\", điểm đã được hoàn lại"), format!("[Wishly] \"{item}\" gagal dibeli, poin dikembalikan")),
            l.pick(
                format!("你支持的「{item}」（清單《{title}》）代購未成功，你贊助的點數已全數退回錢包。\n查看我的點數：{wallet}\n"),
                format!("The purchase of \"{item}\" (list \"{title}\"), which you backed, was unsuccessful. All the points you contributed have been refunded to your wallet.\nView my points: {wallet}\n"),
                format!("Việc mua \"{item}\" (danh sách \"{title}\") mà bạn ủng hộ không thành công. Toàn bộ điểm bạn đã tài trợ đã được hoàn vào ví.\nXem điểm của tôi: {wallet}\n"),
                format!("Pembelian \"{item}\" (wishlist \"{title}\") yang kamu dukung tidak berhasil. Semua poin yang kamu pakai untuk patungan sudah dikembalikan ke dompetmu.\nLihat poinku: {wallet}\n"),
            ),
        ),
        "funding.expired" => (
            l.pick(format!("【Wishly】《{item}》募集期限已到"), format!("[Wishly] The funding period for \"{item}\" has ended"), format!("[Wishly] \"{item}\" đã hết hạn góp quà"), format!("[Wishly] Masa penggalangan \"{item}\" sudah berakhir")),
            l.pick(
                format!("「{item}」（清單《{title}》）在期限內未達標。你的點數會再保留 7 天：期間可到錢包撤回，或轉投到同一份清單的其他品項；逾期未處理會自動退回錢包。\n處理我的贊助：{wallet}\n"),
                format!("\"{item}\" (list \"{title}\") did not reach its goal in time. Your points are held for another 7 days: you can withdraw them in your wallet or move them to another item on the same list; if you do nothing they are refunded to your wallet automatically.\nManage my contributions: {wallet}\n"),
                format!("\"{item}\" (danh sách \"{title}\") chưa đạt mục tiêu trong thời hạn. Điểm của bạn được giữ thêm 7 ngày: bạn có thể rút về ví hoặc chuyển sang món khác trong cùng danh sách; nếu không xử lý, điểm sẽ tự động hoàn vào ví.\nQuản lý khoản tài trợ của tôi: {wallet}\n"),
                format!("\"{item}\" (wishlist \"{title}\") tidak mencapai target tepat waktu. Poinmu ditahan 7 hari lagi: kamu bisa menariknya ke dompet atau memindahkannya ke barang lain di wishlist yang sama; kalau tidak diurus, poin otomatis dikembalikan ke dompetmu.\nKelola patunganku: {wallet}\n"),
            ),
        ),
        "item.removed" => (
            l.pick(format!("【Wishly】《{item}》已被移除，點數已退回"), format!("[Wishly] \"{item}\" was removed; points refunded"), format!("[Wishly] \"{item}\" đã bị gỡ, điểm đã được hoàn lại"), format!("[Wishly] \"{item}\" dihapus, poin dikembalikan")),
            l.pick(
                format!("清單《{title}》的建立者移除了「{item}」（或封存了清單），你贊助的點數已退回錢包。\n查看我的點數：{wallet}\n"),
                format!("The owner of list \"{title}\" removed \"{item}\" (or archived the list), and the points you contributed have been refunded to your wallet.\nView my points: {wallet}\n"),
                format!("Chủ danh sách \"{title}\" đã gỡ \"{item}\" (hoặc lưu trữ danh sách), điểm bạn đã tài trợ đã được hoàn vào ví.\nXem điểm của tôi: {wallet}\n"),
                format!("Pemilik wishlist \"{title}\" menghapus \"{item}\" (atau mengarsipkan wishlist), dan poin yang kamu pakai untuk patungan sudah dikembalikan ke dompetmu.\nLihat poinku: {wallet}\n"),
            ),
        ),
        "claim.confirmation" => {
            let by = at_str(l, taipei(payload, "expires_at"));
            (
                l.pick(format!("【Wishly】已記下：由你送「{item}」"), format!("[Wishly] Noted: you're giving \"{item}\""), format!("[Wishly] Đã ghi nhận: bạn sẽ tặng \"{item}\""), format!("[Wishly] Tercatat: kamu yang kasih \"{item}\"")),
                l.pick(
                    format!("已記下由你送「{item}」（清單《{title}》），謝謝你的心意。\n請在 {by}前標記已購買，逾期會釋出給其他朋友。\n我的送禮：{manage}\n"),
                    format!("It's recorded that you're giving \"{item}\" (list \"{title}\"). Thank you for your kindness.\nPlease mark it as purchased by {by}; otherwise it will be released to other friends.\nMy gifts: {manage}\n"),
                    format!("Đã ghi nhận bạn sẽ tặng \"{item}\" (danh sách \"{title}\"). Cảm ơn tấm lòng của bạn.\nVui lòng đánh dấu đã mua trước {by}; quá hạn sẽ được nhường cho bạn bè khác.\nQuà tôi tặng: {manage}\n"),
                    format!("Tercatat: kamu yang kasih \"{item}\" (wishlist \"{title}\"). Terima kasih atas niat baikmu.\nMohon tandai sudah dibeli sebelum {by}; kalau tidak, barang ini dilepas untuk teman lain.\nHadiah dariku: {manage}\n"),
                ),
            )
        }
        "claim.cancelled_by_owner" => {
            let reason = payload["reason"].as_str().map(|r| {
                l.pick(format!("原因：{r}\n"), format!("Reason: {r}\n"), format!("Lý do: {r}\n"), format!("Alasan: {r}\n"))
            }).unwrap_or_default();
            (
                l.pick(format!("【Wishly】你對「{item}」的認領已被取消"), format!("[Wishly] Your claim on \"{item}\" was cancelled"), format!("[Wishly] Lượt nhận \"{item}\" của bạn đã bị hủy"), format!("[Wishly] Klaimmu atas \"{item}\" dibatalkan")),
                l.pick(
                    format!("清單《{title}》的建立者取消了你對「{item}」的認領。若你已經買了，請自行處理這份禮物。\n{reason}我的送禮：{manage}\n"),
                    format!("The owner of list \"{title}\" cancelled your claim on \"{item}\". If you've already bought it, please handle the gift yourself.\n{reason}My gifts: {manage}\n"),
                    format!("Chủ danh sách \"{title}\" đã hủy lượt nhận \"{item}\" của bạn. Nếu bạn đã mua, vui lòng tự xử lý món quà.\n{reason}Quà tôi tặng: {manage}\n"),
                    format!("Pemilik wishlist \"{title}\" membatalkan klaimmu atas \"{item}\". Kalau kamu sudah membelinya, mohon urus hadiahnya sendiri.\n{reason}Hadiah dariku: {manage}\n"),
                ),
            )
        }
        // 寄給擁有者：不提是誰取消，也不帶品項名稱
        "claim.cancelled_by_donor" => (
            l.pick(format!("【Wishly】《{title}》有一份禮物取消了"), format!("[Wishly] A gift on \"{title}\" was cancelled"), format!("[Wishly] Một món quà trong \"{title}\" đã bị hủy"), format!("[Wishly] Satu hadiah di \"{title}\" dibatalkan")),
            l.pick(
                format!("《{title}》有一份已購買的禮物被取消了，品項已重新開放認領。\n{dash}\n"),
                format!("A gift that had been marked as purchased on \"{title}\" was cancelled, and the item is open for claiming again.\n{dash}\n"),
                format!("Một món quà đã mua trong \"{title}\" đã bị hủy, món này được mở lại để nhận.\n{dash}\n"),
                format!("Satu hadiah yang sudah dibeli di \"{title}\" dibatalkan, dan barangnya dibuka lagi untuk diklaim.\n{dash}\n"),
            ),
        ),
        "funding.released" => (
            l.pick(format!("【Wishly】《{item}》的點數已退回錢包"), format!("[Wishly] Points for \"{item}\" refunded to your wallet"), format!("[Wishly] Điểm cho \"{item}\" đã hoàn vào ví"), format!("[Wishly] Poin untuk \"{item}\" dikembalikan ke dompet")),
            l.pick(
                format!("「{item}」（清單《{title}》）的 7 天選擇期已結束，你的點數已自動退回錢包。\n查看我的點數：{wallet}\n"),
                format!("The 7-day choice period for \"{item}\" (list \"{title}\") has ended, and your points have been refunded to your wallet automatically.\nView my points: {wallet}\n"),
                format!("Thời gian 7 ngày lựa chọn của \"{item}\" (danh sách \"{title}\") đã kết thúc, điểm của bạn đã tự động hoàn vào ví.\nXem điểm của tôi: {wallet}\n"),
                format!("Masa pilih 7 hari untuk \"{item}\" (wishlist \"{title}\") sudah berakhir, dan poinmu otomatis dikembalikan ke dompet.\nLihat poinku: {wallet}\n"),
            ),
        ),
        "order.partial_refund" => (
            l.pick(format!("【Wishly】《{item}》實際花費較低，差額已退回"), format!("[Wishly] \"{item}\" cost less; the difference was refunded"), format!("[Wishly] \"{item}\" tốn ít hơn, phần chênh lệch đã hoàn lại"), format!("[Wishly] \"{item}\" lebih murah, selisihnya dikembalikan")),
            l.pick(
                format!("「{item}」（清單《{title}》）的實際花費低於目標，差額已依比例退回你的錢包。\n查看我的點數：{wallet}\n"),
                format!("The actual cost of \"{item}\" (list \"{title}\") was lower than the goal, and the difference has been refunded to your wallet in proportion.\nView my points: {wallet}\n"),
                format!("Chi phí thực tế của \"{item}\" (danh sách \"{title}\") thấp hơn mục tiêu, phần chênh lệch đã được hoàn vào ví của bạn theo tỷ lệ.\nXem điểm của tôi: {wallet}\n"),
                format!("Biaya sebenarnya \"{item}\" (wishlist \"{title}\") lebih rendah dari target, dan selisihnya sudah dikembalikan ke dompetmu secara proporsional.\nLihat poinku: {wallet}\n"),
            ),
        ),
        "owner.funded" => (
            l.pick(format!("【Wishly】你的《{item}》集資達標了"), format!("[Wishly] Your \"{item}\" has reached its goal"), format!("[Wishly] \"{item}\" của bạn đã đạt mục tiêu"), format!("[Wishly] \"{item}\" milikmu sudah mencapai target")),
            l.pick(
                format!("你清單《{title}》的「{item}」已集資達標，營運團隊會開始代購。\n{dash}\n"),
                format!("\"{item}\" on your list \"{title}\" has reached its funding goal. Our team will start purchasing it.\n{dash}\n"),
                format!("\"{item}\" trong danh sách \"{title}\" của bạn đã đạt mục tiêu góp quà, đội ngũ của chúng tôi sẽ bắt đầu mua hộ.\n{dash}\n"),
                format!("\"{item}\" di wishlist \"{title}\" milikmu sudah mencapai target patungan. Tim kami akan mulai membelikannya.\n{dash}\n"),
            ),
        ),
        "owner.shipped" => (
            l.pick(format!("【Wishly】你的《{item}》已出貨"), format!("[Wishly] Your \"{item}\" has shipped"), format!("[Wishly] \"{item}\" của bạn đã được gửi đi"), format!("[Wishly] \"{item}\" milikmu sudah dikirim")),
            l.pick(
                format!("你清單《{title}》的「{item}」已出貨。\n{dash}\n"),
                format!("\"{item}\" on your list \"{title}\" has shipped.\n{dash}\n"),
                format!("\"{item}\" trong danh sách \"{title}\" của bạn đã được gửi đi.\n{dash}\n"),
                format!("\"{item}\" di wishlist \"{title}\" milikmu sudah dikirim.\n{dash}\n"),
            ),
        ),
        "owner.delivered" => (
            l.pick(format!("【Wishly】你的《{item}》已送達"), format!("[Wishly] Your \"{item}\" has been delivered"), format!("[Wishly] \"{item}\" của bạn đã được giao"), format!("[Wishly] \"{item}\" milikmu sudah sampai")),
            l.pick(
                format!("你清單《{title}》的「{item}」已送達。\n{dash}\n"),
                format!("\"{item}\" on your list \"{title}\" has been delivered.\n{dash}\n"),
                format!("\"{item}\" trong danh sách \"{title}\" của bạn đã được giao.\n{dash}\n"),
                format!("\"{item}\" di wishlist \"{title}\" milikmu sudah sampai.\n{dash}\n"),
            ),
        ),
        "owner.order_failed" => (
            l.pick(format!("【Wishly】你的《{item}》代購未成功"), format!("[Wishly] The purchase of your \"{item}\" was unsuccessful"), format!("[Wishly] Việc mua \"{item}\" của bạn không thành công"), format!("[Wishly] Pembelian \"{item}\" milikmu tidak berhasil")),
            l.pick(
                format!("你清單《{title}》的「{item}」代購未成功。\n{dash}\n"),
                format!("The purchase of \"{item}\" on your list \"{title}\" was unsuccessful.\n{dash}\n"),
                format!("Việc mua \"{item}\" trong danh sách \"{title}\" của bạn không thành công.\n{dash}\n"),
                format!("Pembelian \"{item}\" di wishlist \"{title}\" milikmu tidak berhasil.\n{dash}\n"),
            ),
        ),
        // 只帶人數，不帶任何捐助者身分
        "event.summary" => {
            let n = payload["givers"].as_i64().unwrap_or(0);
            (
                l.pick(format!("【Wishly】有 {n} 位朋友為《{title}》送上心意"), format!("[Wishly] {n} friends sent their love for \"{title}\""), format!("[Wishly] {n} người bạn đã gửi tấm lòng cho \"{title}\""), format!("[Wishly] {n} teman memberi hadiah untuk \"{title}\"")),
                l.pick(
                    format!("你的清單《{title}》活動日已過，共有 {n} 位朋友為你送上心意。\n{dash}\n"),
                    format!("The event day for your list \"{title}\" has passed, and {n} friends sent their love.\n{dash}\n"),
                    format!("Ngày sự kiện của danh sách \"{title}\" đã qua, có {n} người bạn đã gửi tấm lòng đến bạn.\n{dash}\n"),
                    format!("Hari acara wishlist \"{title}\" sudah lewat, dan {n} teman memberi hadiah untukmu.\n{dash}\n"),
                ),
            )
        }
        // general = 公益清單（無事件的組織清單）：用「清單」而非「據點」
        "site.paused" if payload["general"].as_bool() == Some(true) => (
            l.pick(format!("【Wishly】公益清單《{title}》已暫停"), format!("[Wishly] Charity list \"{title}\" is paused"), format!("[Wishly] Danh sách từ thiện \"{title}\" đã tạm dừng"), format!("[Wishly] Daftar amal \"{title}\" dijeda")),
            l.pick(
                format!("你支持的公益清單《{title}》已暫停。請先不要寄出物資，到「我的送禮」確認最新狀況。\n我的送禮：{manage}\n"),
                format!("The charity list \"{title}\" you're supporting is paused. Please hold off on sending supplies and check the latest status in My gifts.\nMy gifts: {manage}\n"),
                format!("Danh sách từ thiện \"{title}\" bạn ủng hộ đã tạm dừng. Vui lòng chưa gửi vật phẩm và xem tình hình mới nhất trong Quà tôi tặng.\nQuà tôi tặng: {manage}\n"),
                format!("Daftar amal \"{title}\" yang kamu dukung dijeda. Mohon jangan kirim barang dulu dan cek kabar terbaru di Hadiah dariku.\nHadiah dariku: {manage}\n"),
            ),
        ),
        "site.paused" => (
            l.pick(format!("【Wishly】據點《{title}》已暫停"), format!("[Wishly] Site \"{title}\" is paused"), format!("[Wishly] Điểm \"{title}\" đã tạm dừng"), format!("[Wishly] Lokasi \"{title}\" dijeda")),
            l.pick(
                format!("你支持的據點《{title}》已暫停。請先不要寄出物資，到「我的送禮」確認最新狀況。\n我的送禮：{manage}\n"),
                format!("The relief site \"{title}\" you're supporting is paused. Please hold off on sending supplies and check the latest status in My gifts.\nMy gifts: {manage}\n"),
                format!("Điểm cứu trợ \"{title}\" bạn ủng hộ đã tạm dừng. Vui lòng chưa gửi vật phẩm và xem tình hình mới nhất trong Quà tôi tặng.\nQuà tôi tặng: {manage}\n"),
                format!("Lokasi bantuan \"{title}\" yang kamu dukung dijeda. Mohon jangan kirim barang dulu dan cek kabar terbaru di Hadiah dariku.\nHadiah dariku: {manage}\n"),
            ),
        ),
        "friend.accepted" => {
            let from = payload["from_name"].as_str().unwrap_or_default();
            (
                l.pick(format!("【Wishly】{from} 接受了你的好友邀請"), format!("[Wishly] {from} accepted your friend request"), format!("[Wishly] {from} đã chấp nhận lời mời kết bạn của bạn"), format!("[Wishly] {from} menerima permintaan pertemananmu")),
                l.pick(
                    format!("{from} 接受了你的好友邀請，你們現在是好友了。\n我的好友：{base}/friends\n"),
                    format!("{from} accepted your friend request, and you're now friends.\nMy friends: {base}/friends\n"),
                    format!("{from} đã chấp nhận lời mời kết bạn của bạn, hai bạn giờ là bạn bè.\nBạn bè của tôi: {base}/friends\n"),
                    format!("{from} menerima permintaan pertemananmu, kalian sekarang berteman.\nTemanku: {base}/friends\n"),
                ),
            )
        }
        "topup.credited" => {
            let a = payload["amount"].as_i64().unwrap_or(0);
            (
                l.pick(format!("【Wishly】儲值 NT${a} 已入帳"), format!("[Wishly] Top-up of NT${a} credited"), format!("[Wishly] Đã nạp NT${a} vào ví"), format!("[Wishly] Top-up NT${a} sudah masuk")),
                l.pick(
                    format!("你的儲值 NT${a} 已入帳，可以到錢包查看。\n查看我的點數：{wallet}\n"),
                    format!("Your top-up of NT${a} has been credited. You can check it in your wallet.\nView my points: {wallet}\n"),
                    format!("Khoản nạp NT${a} của bạn đã được ghi vào ví. Bạn có thể xem trong ví.\nXem điểm của tôi: {wallet}\n"),
                    format!("Top-up NT${a} kamu sudah masuk. Kamu bisa melihatnya di dompet.\nLihat poinku: {wallet}\n"),
                ),
            )
        }
        "topup.expired" => {
            let a = payload["amount"].as_i64().unwrap_or(0);
            (
                l.pick("【Wishly】儲值訂單已失效".into(), "[Wishly] Top-up order expired".into(), "[Wishly] Đơn nạp tiền đã hết hiệu lực".into(), "[Wishly] Pesanan top-up kedaluwarsa".into()),
                l.pick(
                    format!("你的儲值 NT${a} 繳費期限已過，訂單已失效。若仍要儲值，請重新建立訂單。\n我的錢包：{wallet}\n"),
                    format!("The payment deadline for your NT${a} top-up has passed and the order has expired. To top up, please create a new order.\nMy wallet: {wallet}\n"),
                    format!("Hạn thanh toán khoản nạp NT${a} của bạn đã qua và đơn đã hết hiệu lực. Nếu vẫn muốn nạp, vui lòng tạo đơn mới.\nVí của tôi: {wallet}\n"),
                    format!("Batas pembayaran top-up NT${a} kamu sudah lewat dan pesanan kedaluwarsa. Kalau masih mau top-up, buat pesanan baru.\nDompetku: {wallet}\n"),
                ),
            )
        }
        "cash_refund.updated" => {
            let a = payload["amount"].as_i64().unwrap_or(0);
            let note = payload["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("-");
            let done = payload["status"].as_str() == Some("completed");
            let (sz, se, sv, si, rz, re, rv, ri) = if done {
                ("已完成", "completed", "đã hoàn tất", "selesai", "已完成退款", "has been completed", "đã được hoàn tất", "sudah selesai")
            } else {
                ("未通過", "was not approved", "không được duyệt", "tidak disetujui", "未通過審核", "was not approved", "không được duyệt", "tidak disetujui")
            };
            (
                l.pick(format!("【Wishly】現金退款申請{sz}"), format!("[Wishly] Your cash refund request {se}"), format!("[Wishly] Yêu cầu hoàn tiền mặt {sv}"), format!("[Wishly] Permintaan pengembalian dana tunai {si}")),
                l.pick(
                    format!("你申請的現金退款 NT${a} {rz}。\n備註：{note}\n我的錢包：{wallet}\n"),
                    format!("Your cash refund request of NT${a} {re}.\nNote: {note}\nMy wallet: {wallet}\n"),
                    format!("Yêu cầu hoàn tiền mặt NT${a} của bạn {rv}.\nGhi chú: {note}\nVí của tôi: {wallet}\n"),
                    format!("Permintaan pengembalian dana tunai NT${a} kamu {ri}.\nCatatan: {note}\nDompetku: {wallet}\n"),
                ),
            )
        }
        "wallet.frozen" => (
            l.pick("【Wishly】你的錢包已凍結".into(), "[Wishly] Your wallet was frozen".into(), "[Wishly] Ví của bạn đã bị đóng băng".into(), "[Wishly] Dompetmu dibekukan".into()),
            l.pick(
                format!("你的點數錢包已被凍結，暫時無法使用點數。如有疑問請依服務條款聯絡客服。\n服務條款與客服：{base}/terms\n"),
                format!("Your points wallet has been frozen and points can't be used for now. If you have questions, contact support as described in the terms.\nTerms and support: {base}/terms\n"),
                format!("Ví điểm của bạn đã bị đóng băng, tạm thời không dùng được điểm. Nếu có thắc mắc, vui lòng liên hệ hỗ trợ theo điều khoản.\nĐiều khoản và hỗ trợ: {base}/terms\n"),
                format!("Dompet poinmu dibekukan dan poin tidak bisa dipakai untuk sementara. Kalau ada pertanyaan, hubungi dukungan sesuai ketentuan layanan.\nKetentuan dan dukungan: {base}/terms\n"),
            ),
        ),
        "wallet.unfrozen" => (
            l.pick("【Wishly】你的錢包已解除凍結".into(), "[Wishly] Your wallet was unfrozen".into(), "[Wishly] Ví của bạn đã được mở khóa".into(), "[Wishly] Dompetmu dibuka kembali".into()),
            l.pick(
                format!("你的點數錢包已解除凍結，可以正常使用。\n我的錢包：{wallet}\n"),
                format!("Your points wallet has been unfrozen and works normally again.\nMy wallet: {wallet}\n"),
                format!("Ví điểm của bạn đã được mở khóa và dùng bình thường trở lại.\nVí của tôi: {wallet}\n"),
                format!("Dompet poinmu sudah dibuka kembali dan bisa dipakai seperti biasa.\nDompetku: {wallet}\n"),
            ),
        ),
        "wallet.chargeback" => {
            let (a, d) = (payload["amount"].as_i64().unwrap_or(0), payload["debt"].as_i64().unwrap_or(0));
            (
                l.pick(format!("【Wishly】銀行爭議扣回 {a} 點"), format!("[Wishly] {a} points were charged back"), format!("[Wishly] Đã thu hồi {a} điểm do tranh chấp ngân hàng"), format!("[Wishly] {a} poin ditarik karena sengketa bank")),
                l.pick(
                    format!("因銀行爭議，你的錢包被扣回 {a} 點；目前欠款 {d} 點。如有疑問請聯絡客服。\n服務條款與客服：{base}/terms\n"),
                    format!("Because of a bank dispute, {a} points were deducted from your wallet; your outstanding debt is {d} points. Contact support if you have questions.\nTerms and support: {base}/terms\n"),
                    format!("Do tranh chấp ngân hàng, ví của bạn bị trừ {a} điểm; hiện còn nợ {d} điểm. Nếu có thắc mắc, vui lòng liên hệ hỗ trợ.\nĐiều khoản và hỗ trợ: {base}/terms\n"),
                    format!("Karena sengketa bank, {a} poin ditarik dari dompetmu; utang saat ini {d} poin. Hubungi dukungan kalau ada pertanyaan.\nKetentuan dan dukungan: {base}/terms\n"),
                ),
            )
        }
        "wishlist.moderated" => {
            let hidden = payload["hidden"].as_bool().unwrap_or(true);
            let reason = payload["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("-");
            if hidden {
                (
                    l.pick(format!("【Wishly】清單《{title}》已被下架"), format!("[Wishly] Your list \"{title}\" was taken down"), format!("[Wishly] Danh sách \"{title}\" đã bị gỡ"), format!("[Wishly] Wishlist \"{title}\" diturunkan")),
                    l.pick(
                        format!("你的清單《{title}》已被下架。\n原因：{reason}\n如有疑問請聯絡客服：{base}/terms\n"),
                        format!("Your list \"{title}\" has been taken down.\nReason: {reason}\nIf you have questions, contact support: {base}/terms\n"),
                        format!("Danh sách \"{title}\" của bạn đã bị gỡ.\nLý do: {reason}\nNếu có thắc mắc, vui lòng liên hệ hỗ trợ: {base}/terms\n"),
                        format!("Wishlist \"{title}\" milikmu diturunkan.\nAlasan: {reason}\nKalau ada pertanyaan, hubungi dukungan: {base}/terms\n"),
                    ),
                )
            } else {
                (
                    l.pick(format!("【Wishly】清單《{title}》已恢復"), format!("[Wishly] Your list \"{title}\" was restored"), format!("[Wishly] Danh sách \"{title}\" đã được khôi phục"), format!("[Wishly] Wishlist \"{title}\" dipulihkan")),
                    l.pick(
                        format!("你的清單《{title}》已恢復上架。\n{dash}\n"),
                        format!("Your list \"{title}\" has been restored.\n{dash}\n"),
                        format!("Danh sách \"{title}\" của bạn đã được khôi phục.\n{dash}\n"),
                        format!("Wishlist \"{title}\" milikmu sudah dipulihkan.\n{dash}\n"),
                    ),
                )
            }
        }
        "account.suspended" => (
            l.pick("【Wishly】你的帳號已被停權".into(), "[Wishly] Your account was suspended".into(), "[Wishly] Tài khoản của bạn đã bị đình chỉ".into(), "[Wishly] Akunmu ditangguhkan".into()),
            l.pick(
                format!("你的帳號已被停權，暫時無法使用。如有疑問請依服務條款聯絡客服。\n服務條款與客服：{base}/terms\n"),
                format!("Your account has been suspended and can't be used for now. If you have questions, contact support as described in the terms.\nTerms and support: {base}/terms\n"),
                format!("Tài khoản của bạn đã bị đình chỉ và tạm thời không dùng được. Nếu có thắc mắc, vui lòng liên hệ hỗ trợ theo điều khoản.\nĐiều khoản và hỗ trợ: {base}/terms\n"),
                format!("Akunmu ditangguhkan dan tidak bisa dipakai untuk sementara. Kalau ada pertanyaan, hubungi dukungan sesuai ketentuan layanan.\nKetentuan dan dukungan: {base}/terms\n"),
            ),
        ),
        "account.restored" => (
            l.pick("【Wishly】你的帳號已恢復".into(), "[Wishly] Your account was restored".into(), "[Wishly] Tài khoản của bạn đã được khôi phục".into(), "[Wishly] Akunmu dipulihkan".into()),
            l.pick(
                format!("你的帳號已恢復，可以正常使用。\n{dash}\n"),
                format!("Your account has been restored and works normally again.\n{dash}\n"),
                format!("Tài khoản của bạn đã được khôi phục và dùng bình thường trở lại.\n{dash}\n"),
                format!("Akunmu sudah dipulihkan dan bisa dipakai seperti biasa.\n{dash}\n"),
            ),
        ),
        "org.permit_reviewed" => {
            let name = payload["display_name"].as_str().unwrap_or("");
            let no = payload["permit_no"].as_str().unwrap_or("");
            let note = payload["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("-");
            let url = format!("{base}/orgs/{}#permits", payload["org_id"].as_str().unwrap_or(""));
            let (z, e, v, i) = ("已核准", "approved", "đã được duyệt", "disetujui");
            (
                l.pick(format!("【Wishly】勸募許可 {no} {z}"), format!("[Wishly] Fundraising permit {no} {e}"), format!("[Wishly] Giấy phép gây quỹ {no} {v}"), format!("[Wishly] Izin penggalangan dana {no} {i}")),
                l.pick(
                    format!("組織「{name}」的勸募許可 {no} {z}。\n審核備註：{note}\n勸募許可區：{url}\n"),
                    format!("The fundraising permit {no} of \"{name}\" was {e}.\nReview note: {note}\nPermits section: {url}\n"),
                    format!("Giấy phép gây quỹ {no} của \"{name}\" {v}.\nGhi chú xét duyệt: {note}\nMục giấy phép: {url}\n"),
                    format!("Izin penggalangan dana {no} milik \"{name}\" {i}.\nCatatan peninjauan: {note}\nBagian izin: {url}\n"),
                ),
            )
        }
        "org.event_hidden" => {
            let name = payload["display_name"].as_str().unwrap_or("");
            let ev = payload["event_title"].as_str().unwrap_or("");
            let reason = payload["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("-");
            let url = format!("{base}/orgs/{}", payload["org_id"].as_str().unwrap_or(""));
            (
                l.pick(format!("【Wishly】事件「{ev}」已下架"), format!("[Wishly] Event \"{ev}\" was taken down"), format!("[Wishly] Sự kiện \"{ev}\" đã bị gỡ"), format!("[Wishly] Acara \"{ev}\" diturunkan")),
                l.pick(
                    format!("組織「{name}」的事件「{ev}」已下架，所屬救災據點已暫停。\n原因：{reason}\n組織後台：{url}\n"),
                    format!("The event \"{ev}\" of \"{name}\" has been taken down, and its relief sites are paused.\nReason: {reason}\nOrganization dashboard: {url}\n"),
                    format!("Sự kiện \"{ev}\" của \"{name}\" đã bị gỡ, các điểm cứu trợ thuộc sự kiện đã tạm dừng.\nLý do: {reason}\nTrang quản trị tổ chức: {url}\n"),
                    format!("Acara \"{ev}\" milik \"{name}\" diturunkan, dan lokasi bantuan di bawahnya dijeda.\nAlasan: {reason}\nDasbor organisasi: {url}\n"),
                ),
            )
        }
        "org.event_restored" => {
            let name = payload["display_name"].as_str().unwrap_or("");
            let ev = payload["event_title"].as_str().unwrap_or("");
            let n = payload["restored"].as_i64().unwrap_or(0);
            let url = format!("{base}/orgs/{}", payload["org_id"].as_str().unwrap_or(""));
            (
                l.pick(format!("【Wishly】事件「{ev}」已恢復上架"), format!("[Wishly] Event \"{ev}\" is back up"), format!("[Wishly] Sự kiện \"{ev}\" đã được khôi phục"), format!("[Wishly] Acara \"{ev}\" ditayangkan kembali")),
                l.pick(
                    format!("組織「{name}」的事件「{ev}」已恢復上架，{n} 個因下架而暫停的救災據點已恢復營運。\n組織後台：{url}\n"),
                    format!("The event \"{ev}\" of \"{name}\" is back up, and {n} relief site(s) paused by the takedown have resumed.\nOrganization dashboard: {url}\n"),
                    format!("Sự kiện \"{ev}\" của \"{name}\" đã được khôi phục, {n} điểm cứu trợ bị tạm dừng do gỡ sự kiện đã hoạt động lại.\nTrang quản trị tổ chức: {url}\n"),
                    format!("Acara \"{ev}\" milik \"{name}\" ditayangkan kembali, dan {n} lokasi bantuan yang dijeda karena penurunan sudah beroperasi lagi.\nDasbor organisasi: {url}\n"),
                ),
            )
        }
        "auth.mfa_enabled" => (
            l.pick("【Wishly】兩步驟驗證已啟用".into(), "[Wishly] Two-step verification enabled".into(), "[Wishly] Đã bật xác minh hai bước".into(), "[Wishly] Verifikasi dua langkah diaktifkan".into()),
            l.pick(
                format!("你的帳號剛剛啟用了兩步驟驗證。\n若非本人操作，請立即檢查帳號設定。\n帳號設定：{base}/settings\n這是帳號安全通知。"),
                format!("Two-step verification was just enabled on your account.\nIf this wasn't you, check your account settings right away.\nAccount settings: {base}/settings\nThis is an account security notice."),
                format!("Xác minh hai bước vừa được bật cho tài khoản của bạn.\nNếu không phải bạn thực hiện, hãy kiểm tra cài đặt tài khoản ngay.\nCài đặt tài khoản: {base}/settings\nĐây là thông báo bảo mật tài khoản."),
                format!("Verifikasi dua langkah baru saja diaktifkan di akunmu.\nKalau bukan kamu yang melakukannya, segera periksa pengaturan akun.\nPengaturan akun: {base}/settings\nIni adalah pemberitahuan keamanan akun."),
            ),
        ),
        "auth.recovery_regenerated" => (
            l.pick("【Wishly】復原碼已重新產生".into(), "[Wishly] Recovery codes regenerated".into(), "[Wishly] Mã khôi phục đã được tạo lại".into(), "[Wishly] Kode pemulihan dibuat ulang".into()),
            l.pick(
                format!("你的帳號剛剛重新產生了兩步驟驗證復原碼，舊的復原碼已失效。\n若非本人操作，請立即檢查帳號設定。\n帳號設定：{base}/settings\n這是帳號安全通知。"),
                format!("The two-step verification recovery codes on your account were just regenerated, and the old codes no longer work.\nIf this wasn't you, check your account settings right away.\nAccount settings: {base}/settings\nThis is an account security notice."),
                format!("Mã khôi phục xác minh hai bước của tài khoản bạn vừa được tạo lại, các mã cũ không còn dùng được.\nNếu không phải bạn thực hiện, hãy kiểm tra cài đặt tài khoản ngay.\nCài đặt tài khoản: {base}/settings\nĐây là thông báo bảo mật tài khoản."),
                format!("Kode pemulihan verifikasi dua langkah di akunmu baru saja dibuat ulang, dan kode lama tidak berlaku lagi.\nKalau bukan kamu yang melakukannya, segera periksa pengaturan akun.\nPengaturan akun: {base}/settings\nIni adalah pemberitahuan keamanan akun."),
            ),
        ),
        "staff.digest" => {
            // 只列 payload 有的鍵（依角色分流，見 notify_jobs::staff_digest_tick）
            const ITEMS: [(&str, [&str; 4]); 7] = [
                ("reports", ["待處理檢舉", "Open reports", "Báo cáo chờ xử lý", "Laporan menunggu"]),
                ("refunds", ["現金退款", "cash refunds", "hoàn tiền mặt", "pengembalian dana tunai"]),
                ("orgs", ["待審組織", "organizations to review", "tổ chức chờ duyệt", "organisasi perlu ditinjau"]),
                ("orgs_unmanaged", ["無有效管理者的組織", "organizations with no active manager", "tổ chức không có người quản lý", "organisasi tanpa pengelola aktif"]),
                ("permits", ["待審許可", "permits to review", "giấy phép chờ duyệt", "izin perlu ditinjau"]),
                ("orders", ["待處理訂單", "orders to handle", "đơn cần xử lý", "pesanan perlu diurus"]),
                ("failed", ["寄送失敗通知", "failed notifications", "thông báo gửi lỗi", "notifikasi gagal terkirim"]),
            ];
            let list = |i: usize, sep: &str| -> String {
                let s = ITEMS
                    .iter()
                    .filter_map(|(k, n)| {
                        payload[*k].as_i64().map(|v| {
                            // 待審組織另帶逾期件數（等待超過 5 個日曆天，見 staff_digest_tick）
                            let od = if *k == "orgs" { payload["orgs_overdue"].as_i64().filter(|n| *n > 0) } else { None };
                            match od {
                                Some(o) => format!("{} {v} ({})", n[i], [format!("{o} 件逾期"), format!("{o} overdue"), format!("{o} quá hạn"), format!("{o} terlambat")][i]),
                                None => format!("{} {v}", n[i]),
                            }
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(sep);
                let mut c = s.chars();
                c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
            };
            (
                l.pick("【Wishly】今日營運待辦".into(), "[Wishly] Today's operations to-do".into(), "[Wishly] Việc vận hành cần xử lý hôm nay".into(), "[Wishly] Tugas operasional hari ini".into()),
                l.pick(
                    format!("{}。\n後台：{base}/admin\n", list(0, "、")),
                    format!("{}.\nConsole: {base}/admin\n", list(1, ", ")),
                    format!("{}.\nTrang quản trị: {base}/admin\n", list(2, ", ")),
                    format!("{}.\nKonsol: {base}/admin\n", list(3, ", ")),
                ),
            )
        }
        "claim.item_removed" => (
            l.pick("【Wishly】你要送的品項已被移除".into(), "[Wishly] An item you were giving was removed".into(), "[Wishly] Món quà bạn định tặng đã bị gỡ".into(), "[Wishly] Barang yang mau kamu kasih dihapus".into()),
            l.pick(
                format!("清單《{title}》的建立者移除了你要送的品項，這筆認領已取消。\n查看其他品項：{manage}\n"),
                format!("The owner of list \"{title}\" removed an item you were going to give, so your claim has been cancelled.\nSee other items: {manage}\n"),
                format!("Chủ danh sách \"{title}\" đã gỡ món quà bạn định tặng, lượt nhận tặng này đã bị hủy.\nXem các món khác: {manage}\n"),
                format!("Pemilik wishlist \"{title}\" menghapus barang yang mau kamu kasih, jadi klaim ini dibatalkan.\nLihat barang lainnya: {manage}\n"),
            ),
        ),
        "friend.request" => {
            let from = payload["from_name"].as_str().unwrap_or_default();
            (
                l.pick(format!("【Wishly】{from} 想加你為好友"), format!("[Wishly] {from} wants to be your friend"), format!("[Wishly] {from} muốn kết bạn với bạn"), format!("[Wishly] {from} ingin berteman denganmu")),
                l.pick(
                    format!("{from} 向你送出了好友申請。\n接受或婉拒：{base}/friends\n"),
                    format!("{from} sent you a friend request.\nAccept or decline: {base}/friends\n"),
                    format!("{from} đã gửi lời mời kết bạn cho bạn.\nChấp nhận hoặc từ chối: {base}/friends\n"),
                format!("{from} mengirim permintaan pertemanan kepadamu.\nTerima atau tolak: {base}/friends\n"),
            ),
            )
        }
        "claim.item_changed" => {
            // 眾籌認捐在錢包管理，一般捐助在「我的捐助」
            let link = if payload["crowdfund"] == true { &wallet } else { &manage };
            (
                l.pick(format!("【Wishly】你要送的《{item}》內容有更新"), format!("[Wishly] \"{item}\" you're giving was updated"), format!("[Wishly] \"{item}\" bạn định tặng đã được cập nhật"), format!("[Wishly] \"{item}\" yang mau kamu kasih sudah diperbarui")),
                l.pick(
                    format!("清單《{title}》的建立者修改了「{item}」的內容（例如數量、規格或說明）。購買前請再確認一次數量與規格。\n管理我的送禮：{link}\n"),
                    format!("The owner of list \"{title}\" updated \"{item}\" (for example its quantity, spec or description). Please re-check the quantity and spec before buying.\nManage my gifts: {link}\n"),
                    format!("Chủ danh sách \"{title}\" đã cập nhật \"{item}\" (ví dụ số lượng, quy cách hoặc mô tả). Vui lòng kiểm tra lại số lượng và quy cách trước khi mua.\nQuản lý quà tôi tặng: {link}\n"),
                format!("Pemilik wishlist \"{title}\" mengubah \"{item}\" (misalnya jumlah, spesifikasi, atau deskripsi). Mohon cek lagi jumlah dan spesifikasinya sebelum membeli.\nKelola hadiah dariku: {link}\n"),
            ),
            )
        }
        "wishlist.closing" => {
            // 以台北時間顯示；解析失敗就只講「24 小時內」
            let at = taipei(payload, "closes_at");
            let (at_zh, at_en, at_vi, at_id) = match at {
                Some(a) => (format!("{a}（台北時間）"), format!("{a} (Taipei time)"), format!("{a} (giờ Đài Bắc)"), format!("{a} (waktu Taipei)")),
                None => ("24 小時內".into(), "within 24 hours".into(), "trong vòng 24 giờ".into(), "dalam 24 jam".into()),
            };
            (
                l.pick(format!("【Wishly】《{title}》即將結束"), format!("[Wishly] \"{title}\" is about to close"), format!("[Wishly] \"{title}\" sắp kết thúc"), format!("[Wishly] \"{title}\" akan segera ditutup")),
                l.pick(
                    format!("你的清單《{title}》將於 {at_zh}自動結束，屆時朋友不能再認領。\n要延長或取消期限：{editor}\n"),
                    format!("Your list \"{title}\" will close automatically {at_en}, after which friends can no longer claim.\nTo extend or cancel the deadline: {editor}\n"),
                    format!("Danh sách \"{title}\" của bạn sẽ tự động kết thúc vào {at_vi}, sau đó bạn bè không thể nhận tặng nữa.\nĐể gia hạn hoặc hủy thời hạn: {editor}\n"),
                format!("Wishlist \"{title}\" milikmu akan ditutup otomatis pada {at_id}, setelah itu teman tidak bisa mengklaim lagi.\nUntuk memperpanjang atau membatalkan batas waktu: {editor}\n"),
            ),
            )
        }
        "claim.purchase_reminder" => {
            let at = taipei(payload, "expires_at").unwrap_or_default();
            (
                l.pick(format!("【Wishly】還沒買《{item}》嗎？"), format!("[Wishly] Haven't bought \"{item}\" yet?"), format!("[Wishly] Bạn chưa mua \"{item}\"?"), format!("[Wishly] Belum beli \"{item}\"?")),
                if payload["ended"] == true {
                    l.pick(
                        format!("清單《{title}》已結束。如果你已經買好或送出了「{item}」，請在 {at}（台北時間）前標記已購買或已送達；逾期未標記的認領會釋出。\n管理我的送禮：{manage}\n"),
                        format!("The list \"{title}\" has ended. If you've already bought or given \"{item}\", please mark it as purchased or delivered before {at} (Taipei time); unmarked claims will be released after that.\nManage my gifts: {manage}\n"),
                        format!("Danh sách \"{title}\" đã kết thúc. Nếu bạn đã mua hoặc trao \"{item}\", vui lòng đánh dấu đã mua hoặc đã trao trước {at} (giờ Đài Bắc); các lượt nhận tặng chưa đánh dấu sẽ được nhường lại sau thời điểm đó.\nQuản lý quà tôi tặng: {manage}\n"),
                format!("Wishlist \"{title}\" sudah berakhir. Kalau kamu sudah membeli atau memberikan \"{item}\", mohon tandai sebagai sudah dibeli atau sudah sampai sebelum {at} (waktu Taipei); klaim yang belum ditandai akan dilepas setelah itu.\nKelola hadiah dariku: {manage}\n"),
            )
                } else {
                l.pick(
                    format!("還沒買嗎？你在《{title}》認領的「{item}」請在 {at}（台北時間）前標記已購買，或延長 7 天；逾期會自動釋出給其他朋友。\n管理我的送禮：{manage}\n"),
                    format!("Haven't bought it yet? Please mark \"{item}\" from \"{title}\" as purchased before {at} (Taipei time), or extend by 7 days. Otherwise it will be released to other friends.\nManage my gifts: {manage}\n"),
                    format!("Bạn chưa mua? Vui lòng đánh dấu đã mua \"{item}\" trong \"{title}\" trước {at} (giờ Đài Bắc), hoặc gia hạn thêm 7 ngày; quá hạn sẽ tự động nhường cho bạn bè khác.\nQuản lý quà tôi tặng: {manage}\n"),
                format!("Belum beli? Mohon tandai \"{item}\" dari \"{title}\" sebagai sudah dibeli sebelum {at} (waktu Taipei), atau perpanjang 7 hari. Kalau tidak, barang ini akan dilepas untuk teman lain.\nKelola hadiah dariku: {manage}\n"),
            )
                },
            )
        }
        "claim.list_closed" => {
            let at = taipei(payload, "expires_at").unwrap_or_default();
            (
                l.pick(format!("【Wishly】《{title}》已結束，請標記你要送的禮物"), format!("[Wishly] \"{title}\" has ended: please mark the gifts you're giving"), format!("[Wishly] \"{title}\" đã kết thúc: vui lòng đánh dấu quà bạn sẽ tặng"), format!("[Wishly] \"{title}\" sudah berakhir: mohon tandai hadiah yang mau kamu kasih")),
                l.pick(
                    format!("清單《{title}》已結束。如果你已經買好或送出了「{item}」，請到「我的送禮」標記已購買或已送達；{at}（台北時間）前沒有標記的認領會釋出。\n管理我的送禮：{manage}\n"),
                    format!("The list \"{title}\" has ended. If you've already bought or given \"{item}\", please mark it as purchased or delivered in My gifts; claims not marked before {at} (Taipei time) will be released.\nManage my gifts: {manage}\n"),
                    format!("Danh sách \"{title}\" đã kết thúc. Nếu bạn đã mua hoặc trao \"{item}\", vui lòng đánh dấu đã mua hoặc đã giao trong Quà tôi tặng; các món chưa đánh dấu trước {at} (giờ Đài Bắc) sẽ được nhường lại.\nQuản lý quà tôi tặng: {manage}\n"),
                format!("Wishlist \"{title}\" sudah berakhir. Kalau kamu sudah membeli atau memberikan \"{item}\", mohon tandai sebagai sudah dibeli atau sudah sampai di Hadiah dariku; klaim yang belum ditandai sebelum {at} (waktu Taipei) akan dilepas.\nKelola hadiah dariku: {manage}\n"),
            ),
            )
        }
        "claim.expired" if payload["ended"] == true => (
            l.pick(format!("【Wishly】「{item}」已超過購買期限"), format!("[Wishly] \"{item}\" passed its purchase deadline"), format!("[Wishly] \"{item}\" đã quá hạn mua"), format!("[Wishly] \"{item}\" melewati batas waktu pembelian")),
            l.pick(
                format!("清單《{title}》已結束，你認領的「{item}」在期限前沒有標記已購買，這筆認領已取消。\n管理我的送禮：{manage}\n"),
                format!("The list \"{title}\" has ended and \"{item}\" wasn't marked as purchased before the deadline, so your claim has been cancelled.\nManage my gifts: {manage}\n"),
                format!("Danh sách \"{title}\" đã kết thúc và \"{item}\" chưa được đánh dấu đã mua trước hạn, nên lượt nhận của bạn đã bị hủy.\nQuản lý quà tôi tặng: {manage}\n"),
                format!("Wishlist \"{title}\" sudah berakhir dan \"{item}\" tidak ditandai sebagai sudah dibeli sebelum batas waktu, jadi klaimmu dibatalkan.\nKelola hadiah dariku: {manage}\n"),
            ),
        ),
        "claim.expired" => (
            l.pick(format!("【Wishly】「{item}」已超過購買期限"), format!("[Wishly] \"{item}\" passed its purchase deadline"), format!("[Wishly] \"{item}\" đã quá hạn mua"), format!("[Wishly] \"{item}\" melewati batas waktu pembelian")),
            l.pick(
                format!("你在《{title}》認領的「{item}」已超過購買期限，已釋出給其他朋友。\n管理我的送禮：{manage}\n"),
                format!("The purchase deadline for \"{item}\" you claimed on \"{title}\" has passed, so it has been released to other friends.\nManage my gifts: {manage}\n"),
                format!("\"{item}\" bạn nhận trong \"{title}\" đã quá hạn mua và đã được nhường cho bạn bè khác.\nQuản lý quà tôi tặng: {manage}\n"),
                format!("Batas waktu pembelian \"{item}\" yang kamu klaim di \"{title}\" sudah lewat, jadi barang ini dilepas untuk teman lain.\nKelola hadiah dariku: {manage}\n"),
            ),
        ),
        // 寄給清單擁有者：不提捐助者是誰（驚喜模式也安全）
        "item.reopened" => (
            l.pick(format!("【Wishly】《{title}》有品項重新開放認領"), format!("[Wishly] An item on \"{title}\" is open again"), format!("[Wishly] Có món trong \"{title}\" được mở lại"), format!("[Wishly] Ada barang di \"{title}\" yang dibuka lagi")),
            l.pick(
                format!("《{title}》有品項重新開放認領。\n{editor}\n"),
                format!("An item on \"{title}\" is open for claiming again.\n{editor}\n"),
                format!("Có món trong \"{title}\" được mở lại để nhận.\n{editor}\n"),
                format!("Ada barang di \"{title}\" yang dibuka lagi untuk diklaim.\n{editor}\n"),
            ),
        ),
        "birthday.friend" => {
            // 驚喜模式：只提生日與清單，不含任何認捐 / 捐助資訊
            let who = payload["owner_name"].as_str().unwrap_or("");
            let slug = payload["slug"].as_str().unwrap_or("");
            let (m, d) = payload["birthday"].as_str().and_then(|b| b.split_once('-')).map(|(m, d)| (m.trim_start_matches('0'), d.trim_start_matches('0'))).unwrap_or(("", ""));
            (
                l.pick(format!("【Wishly】{who} 的生日快到了"), format!("[Wishly] {who}'s birthday is coming up"), format!("[Wishly] Sắp đến sinh nhật của {who}"), format!("[Wishly] Ulang tahun {who} sudah dekat")),
                l.pick(
                    format!("{who} 的生日是 {m} 月 {d} 日，快到了！\n看看生日清單《{title}》：{base}/s/{slug}\n"),
                    format!("{who}'s birthday is on {m}/{d} and it's coming up!\nTake a look at their birthday list \"{title}\": {base}/s/{slug}\n"),
                    format!("Sinh nhật của {who} vào ngày {d}/{m}, sắp đến rồi!\nXem danh sách sinh nhật \"{title}\" của họ: {base}/s/{slug}\n"),
                    format!("Ulang tahun {who} jatuh pada {d}/{m}, sebentar lagi!\nLihat wishlist ulang tahunnya \"{title}\": {base}/s/{slug}\n"),
                ),
            )
        }
        "profile.date_soon" => {
            let who = payload["owner_name"].as_str().unwrap_or("");
            let t = payload["title"].as_str().unwrap_or("");
            let (m, d) = payload["month_day"].as_str().and_then(|b| b.split_once('-')).map(|(m, d)| (m.trim_start_matches('0'), d.trim_start_matches('0'))).unwrap_or(("", ""));
            (
                l.pick(format!("【Wishly】{who} 的「{t}」快到了"), format!("[Wishly] {who}'s \"{t}\" is coming up"), format!("[Wishly] Sắp đến \"{t}\" của {who}"), format!("[Wishly] \"{t}\" milik {who} sudah dekat")),
                l.pick(
                    format!("{who} 的「{t}」在 {m} 月 {d} 日，快到了！\n"),
                    format!("{who}'s \"{t}\" is on {m}/{d} and it's coming up!\n"),
                    format!("\"{t}\" của {who} vào ngày {d}/{m}, sắp đến rồi!\n"),
                    format!("\"{t}\" milik {who} jatuh pada {d}/{m}, sebentar lagi!\n"),
                ),
            )
        }
        "birthday.nudge" => (
            l.pick("【Wishly】你的生日快到了".into(), "[Wishly] Your birthday is coming up".into(), "[Wishly] Sắp đến sinh nhật của bạn".into(), "[Wishly] Ulang tahunmu sudah dekat".into()),
            l.pick(
                format!("你的生日快到了，開一份生日清單並通知朋友吧。\n{base}/lists/new\n"),
                format!("Your birthday is coming up. Create a birthday list and let your friends know.\n{base}/lists/new\n"),
                format!("Sinh nhật của bạn sắp đến. Hãy tạo danh sách sinh nhật và báo cho bạn bè nhé.\n{base}/lists/new\n"),
                format!("Ulang tahunmu sudah dekat. Buat wishlist ulang tahun dan beri tahu teman-temanmu.\n{base}/lists/new\n"),
            ),
        ),
        "report.resolved" => {
            let done = payload["outcome"].as_str() == Some("actioned");
            (
                l.pick("【Wishly】你的檢舉有結果了".into(), "[Wishly] Update on your report".into(), "[Wishly] Báo cáo của bạn đã có kết quả".into(), "[Wishly] Laporanmu sudah ditinjau".into()),
                if done {
                    l.pick("你的檢舉已處理，我們已採取行動。\n".into(), "Your report has been handled, and we have taken action.\n".into(), "Báo cáo của bạn đã được xử lý và chúng tôi đã có hành động.\n".into(), "Laporanmu sudah ditangani dan kami sudah mengambil tindakan.\n".into())
                } else {
                    l.pick("你的檢舉已審核，未發現違反規範。\n".into(), "Your report has been reviewed, and we found no violation of our rules.\n".into(), "Báo cáo của bạn đã được xem xét, chúng tôi không phát hiện vi phạm quy định.\n".into(), "Laporanmu sudah ditinjau dan kami tidak menemukan pelanggaran aturan.\n".into())
                },
            )
        }
        // payload 刻意不放回覆內文（站內信標題 / 內文凍結在通知列），請使用者到 /support 看
        "support.replied" => (
            l.pick("【Wishly】客服已回覆你的請求".into(), "[Wishly] Support replied to your request".into(), "[Wishly] Bộ phận hỗ trợ đã trả lời yêu cầu của bạn".into(), "[Wishly] Tim dukungan sudah membalas permintaanmu".into()),
            l.pick(
                format!("客服已回覆你的客服請求，請到客服頁查看。\n{base}/support\n"),
                format!("Our support team has replied to your request. See the reply on the support page.\n{base}/support\n"),
                format!("Bộ phận hỗ trợ đã trả lời yêu cầu của bạn. Xem câu trả lời tại trang hỗ trợ.\n{base}/support\n"),
                format!("Tim dukungan sudah membalas permintaanmu. Lihat balasannya di halaman dukungan.\n{base}/support\n"),
            ),
        ),
        // 給營運（support / admin）：payload 為空，不帶工單內文、Email 與提出者身分
        "support.new" => (
            l.pick("【Wishly】有新的客服請求".into(), "[Wishly] New support request".into(), "[Wishly] Có yêu cầu hỗ trợ mới".into(), "[Wishly] Ada permintaan dukungan baru".into()),
            l.pick(
                format!("有新的客服請求等待處理，請到後台查看。\n{base}/admin/support\n"),
                format!("A new support request is waiting. See it in the admin console.\n{base}/admin/support\n"),
                format!("Có yêu cầu hỗ trợ mới đang chờ xử lý. Xem trong trang quản trị.\n{base}/admin/support\n"),
                format!("Ada permintaan dukungan baru yang menunggu. Lihat di konsol admin.\n{base}/admin/support\n"),
            ),
        ),
        "wishlist.supported" => {
            let who = payload["supporter_name"].as_str().unwrap_or_default();
            (
                l.pick(format!("{who} 把你的清單「{title}」放進了他們的願望"), format!("{who} added your list \"{title}\" to their wishes"), format!("{who} đã đưa danh sách \"{title}\" của bạn vào điều ước của họ"), format!("{who} memasukkan wishlist \"{title}\" milikmu ke daftar harapan mereka")),
                l.pick(
                    format!("{who} 把你的清單「{title}」放進了他們的願望，朋友可以從他們的清單找到你。\n我的清單：{base}/dashboard\n"),
                    format!("{who} added your list \"{title}\" to their wishes, so their friends can find you from their list.\nMy lists: {base}/dashboard\n"),
                    format!("{who} đã đưa danh sách \"{title}\" của bạn vào điều ước của họ, bạn bè của họ có thể tìm thấy bạn từ danh sách đó.\nDanh sách của tôi: {base}/dashboard\n"),
                    format!("{who} memasukkan wishlist \"{title}\" milikmu ke daftar harapan mereka, jadi teman-teman mereka bisa menemukanmu dari sana.\nWishlistku: {base}/dashboard\n"),
                ),
            )
        }
        _ => (l.pick("【Wishly】通知".into(), "[Wishly] Notification".into(), "[Wishly] Thông báo".into(), "[Wishly] Pemberitahuan".into()), format!("{base}\n")),
    };
    // 合併通知（worker 步驟 5）：主旨加件數，內文列出其餘品項
    let (subject, body) = match payload
        .get("more_items")
        .and_then(Value::as_array)
        .filter(|m| !m.is_empty())
    {
        Some(more) => {
            let n = more.len() + 1;
            let suffix = l.pick(
                format!("（共 {n} 件）"),
                format!(" ({n} items)"),
                format!(" ({n} món)"),
                format!(" ({n} barang)"),
            );
            let head = l.pick(
                "其他品項：".into(),
                "Other items:".into(),
                "Các món khác:".into(),
                "Barang lainnya:".into(),
            );
            let list: String = more
                .iter()
                .filter_map(Value::as_str)
                .map(|t| format!("- {t}\n"))
                .collect();
            (
                format!("{subject}{suffix}"),
                format!("{body}\n{head}\n{list}"),
            )
        }
        None => (subject, body),
    };
    match payload.get("unsubscribe_url").and_then(Value::as_str) {
        Some(u) => {
            let foot = l.pick(
                format!("退訂此類通知：{u}"),
                format!("Unsubscribe from these notifications: {u}"),
                format!("Hủy nhận loại thông báo này: {u}"),
                format!("Berhenti menerima pemberitahuan semacam ini: {u}"),
            );
            (subject, format!("{body}\n{foot}\n"))
        }
        None => (subject, body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use serde_json::json;

    #[sqlx::test(migrations = "../../db/migrations")]
    async fn full_queue_refunds_attempt_and_holds_push(pool: PgPool) {
        let mut out = Vec::new();
        for _ in 0..2 {
            let id: Uuid = sqlx::query_scalar(
                "INSERT INTO notifications (user_id, channel, kind, attempts) VALUES (gen_random_uuid(), 'email', 'wallet.frozen', 1) RETURNING id",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            out.push(Outbound {
                id,
                kind: "wallet.frozen".into(),
                to: String::new(),
                subject: String::new(),
                body: String::new(),
                attempts: 1,
            });
        }
        let (queued, dropped) = (out[0].id, out[1].id);
        let pushes = [queued, dropped]
            .map(|id| (id, Uuid::new_v4(), id.to_string(), "/".to_string()))
            .to_vec();
        // 容量 2：第一封信與它的推播進得去；第二封信塞不下（先佔一格）
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let filler = tx.clone().try_reserve_owned().unwrap();
        enqueue_jobs(&pool, &tx, out, pushes).await;
        drop(filler);
        let mut got = Vec::new();
        while let Ok(j) = rx.try_recv() {
            got.push(match j {
                Job::Mail(o) => ("mail", o.id.to_string()),
                Job::Push(_, title, _) => ("push", title),
            });
        }
        assert_eq!(got, [("mail", queued.to_string())]);
        for (id, want) in [(queued, 1i16), (dropped, 0)] {
            let a: i16 = sqlx::query_scalar("SELECT attempts FROM notifications WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(a, want);
        }
    }

    #[test]
    fn lang_parse_chinese_variants() {
        for t in [
            "zh-CN",
            "zh-cn",
            "zh-SG",
            "zh-MY",
            "zh-Hans",
            "zh-Hans-CN",
            "zh-hans-sg",
        ] {
            assert_eq!(Lang::parse(t), Lang::Hans, "{t}");
        }
        for t in [
            "zh-TW",
            "zh-HK",
            "zh-MO",
            "zh-Hant",
            "zh-Hant-TW",
            "zh",
            "xx",
            "",
        ] {
            assert_eq!(Lang::parse(t), Lang::Zh, "{t}");
        }
        assert_eq!(Lang::Hans.code(), "zh-CN");
        assert_eq!(Lang::parse(Lang::Hans.code()), Lang::Hans);
    }

    #[test]
    fn hans_render_keeps_user_text() {
        let p = json!({"permit_no": "衛部救字第123號"});
        let (s, b) = render_lang(Lang::Hans, "org.permit_expiring", "", &p);
        let all = format!("{s}{b}");
        assert!(all.contains("衛部救字第123號"), "{all}");
        assert!(!all.contains("卫部救字") && !all.contains("勸募"), "{all}");
        let (s, b) = render_lang(Lang::Hans, "org.permit_expiring", "寶寶清單", &p);
        assert!(
            s.contains("衛部救字第123號") || b.contains("衛部救字第123號"),
            "{s}{b}"
        );
        // 數字字串不可破壞佔位符：12 個較長的值讓許可字號排在第 12 號，再放一個 "12"
        let mut m: serde_json::Map<String, Value> = (0..12)
            .map(|i| (format!("k{i}"), json!(format!("長長長長長長長長{i:02}"))))
            .collect();
        m.insert("permit_no".into(), json!("衛部救字第123號"));
        m.insert("n".into(), json!("12"));
        let (_, b) = render_lang(Lang::Hans, "org.permit_expiring", "", &Value::Object(m));
        assert!(b.contains("衛部救字第123號"), "{b}");
        let (s, b) = render_lang(Lang::Hans, "claim.thank_you", "寶寶清單", &json!({}));
        let all = format!("{s}{b}");
        assert!(all.contains("寶寶清單") && all.contains("谢卡"), "{all}");
    }

    #[test]
    fn site_paused_wording_switches_for_general_lists() {
        // (語系, 公益清單用詞, 救災據點用詞)
        for (lang, general, site) in [
            (Lang::Zh, "公益清單", "據點"),
            (Lang::Hans, "公益清单", "据点"),
            (Lang::En, "Charity list", "Site"),
            (Lang::Vi, "Danh sách từ thiện", "Điểm"),
            (Lang::Id, "Daftar amal", "Lokasi"),
        ] {
            let (s, b) = render_lang(lang, "site.paused", "清單A", &json!({"general": true}));
            assert!(
                s.contains(general) && b.to_lowercase().contains(&general.to_lowercase()),
                "{lang:?} {s} {b}"
            );
            assert!(!s.contains(site), "{lang:?} {s}");
            // 舊通知沒有 general、或為 false，維持據點用詞
            for p in [json!({}), json!({"general": false})] {
                let (s, _) = render_lang(lang, "site.paused", "清單A", &p);
                assert!(s.contains(site) && !s.contains(general), "{lang:?} {s}");
            }
        }
    }

    #[test]
    fn hans_render_is_simplified_and_keeps_brand() {
        let p = json!({});
        let (s, b) = render_lang(Lang::Hans, "auth.password_changed", "", &p);
        assert!(s.contains("【Wishly】密码已变更"), "{s}");
        assert!(
            b.contains("账号") && b.contains("设置") && b.contains("登录") && b.contains("设备"),
            "{b}"
        );
        assert!(
            !b.contains('帳') && !b.contains('設') && !b.contains('裝'),
            "{b}"
        );
        assert!(Lang::to_hans("LINE 登入").contains("LINE"));
    }

    #[test]
    fn quiet_hours_taipei() {
        // 台北 21:00 = UTC 13:00；09:00 = UTC 01:00
        let q = |h, m| quiet_until(Utc.with_ymd_and_hms(2026, 10, 31, h, m, 0).unwrap());
        assert_eq!(q(12, 59), None); // 台北 20:59
        assert_eq!(
            q(13, 0),
            Some(Utc.with_ymd_and_hms(2026, 11, 1, 1, 0, 0).unwrap())
        );
        assert_eq!(
            q(20, 0),
            Some(Utc.with_ymd_and_hms(2026, 11, 1, 1, 0, 0).unwrap())
        ); // 台北 04:00 前一天夜裡也順延到隔天早上
        assert_eq!(
            q(0, 30),
            Some(Utc.with_ymd_and_hms(2026, 10, 31, 1, 0, 0).unwrap())
        ); // 台北 08:30
        assert_eq!(q(1, 0), None); // 台北 09:00
    }

    #[test]
    fn backoff_steps() {
        let s: Vec<u64> = (1..=5).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(s, [60, 300, 1800, 7200, 21600]);
        assert_eq!(MAX_ATTEMPTS, 6);
    }

    #[test]
    fn every_kind_has_copy_in_all_languages() {
        let p = json!({"givers": 2, "amount": 100, "debt": 5, "status": "completed", "from_name": "A", "hidden": true});
        let fallback = |l| render_lang(l, "no.such.kind", "", &p).0;
        for kind in KINDS {
            for l in [Lang::Zh, Lang::Hans, Lang::En, Lang::Vi, Lang::Id] {
                let (s, b) = render_lang(l, kind, "T", &p);
                assert_ne!(s, fallback(l), "{kind} {l:?} 落到預設主旨");
                assert!(!b.trim().is_empty(), "{kind} {l:?}");
            }
            assert!(inbox_link(kind, &p).starts_with('/'), "{kind}");
        }
        assert!(!KINDS.contains(&"event.reminder"));
    }

    #[test]
    fn email_link_matches_inbox_link_for_editor_kinds() {
        for k in ["item.reopened", "wishlist.closing"] {
            for l in [Lang::Zh, Lang::Hans, Lang::En, Lang::Vi, Lang::Id] {
                let (_, b) = render_lang(l, k, "T", &json!({"wishlist_id": "w-1"}));
                assert!(b.contains("/lists/w-1/edit"), "{k} {l:?}");
                assert!(!b.contains("/dashboard"), "{k} {l:?}");
                let (_, b) = render_lang(l, k, "T", &json!({}));
                assert!(b.contains("/dashboard"), "{k} {l:?}");
            }
        }
    }

    #[test]
    fn inbox_link_goes_to_wishlist_editor() {
        let p = json!({"wishlist_id": "w-1"});
        for k in ["item.reopened", "wishlist.closing"] {
            assert_eq!(inbox_link(k, &p), "/lists/w-1/edit", "{k}");
            assert_eq!(
                inbox_link(k, &json!({})),
                "/dashboard",
                "{k}：沒有清單 id 退回儀表板"
            );
        }
    }

    #[test]
    fn inbox_body_is_nonempty_and_linkless() {
        let p = json!({"givers": 2, "amount": 100, "debt": 5, "status": "completed", "from_name": "A", "hidden": true,
                       "unsubscribe_url": "https://x.test/api/v1/unsubscribe?token=t"});
        for kind in KINDS {
            for l in [Lang::Zh, Lang::Hans, Lang::En, Lang::Vi, Lang::Id] {
                let b = inbox_body(&render_lang(l, kind, "T", &p).1);
                assert!(!b.is_empty() && !b.contains("://"), "{kind} {l:?}: {b:?}");
            }
        }
    }

    #[test]
    fn categories() {
        use Category::*;
        for k in [
            "auth.mfa_reset",
            "org.review",
            "staff.digest",
            "account.suspended",
            "wallet.frozen",
            "topup.credited",
            "cash_refund.updated",
            "wishlist.moderated",
            "report.resolved",
            "support.replied",
            "support.new",
            "order.failed",
            "order.partial_refund",
            "funding.expired",
            "funding.released",
            "item.removed",
            "claim.purchase_reminder",
            "claim.cancelled_by_owner",
            "claim.list_closed",
            "claim.item_removed",
            "wishlist.closing",
            "site.paused",
        ] {
            assert_eq!(category(k), Account, "{k}");
        }
        for k in [
            "friend.request",
            "friend.accepted",
            "birthday.friend",
            "birthday.nudge",
            "wishlist.supported",
            "profile.date_soon",
        ] {
            assert_eq!(category(k), Social, "{k}");
        }
        for k in [
            "claim.confirmation",
            "claim.item_changed",
            "claim.expired",
            "owner.funded",
            "event.summary",
            "crowdfund.funded",
            "item.reopened",
        ] {
            assert_eq!(category(k), Gifts, "{k}");
        }
        for k in KINDS {
            category(k); // 全部可分類
        }
    }

    #[test]
    fn email_tiers() {
        use EmailTier::*;
        for k in [
            "auth.mfa_reset",
            "topup.credited",
            "site.paused",
            "wishlist.closing",
            "funding.released",
            "org.invite",
            "org.event_restored",
            "staff.digest",
        ] {
            assert_eq!(email_tier(k), Immediate, "{k}");
        }
        for k in [
            "claim.purchase_reminder",
            "claim.list_closed",
            "claim.cancelled_by_owner",
            "claim.item_removed",
            "support.new",
        ] {
            assert_eq!(email_tier(k), Daytime, "{k}");
            assert_eq!(category(k), Category::Account, "{k}：不可關閉");
        }
        for k in [
            "claim.expired",
            "order.delivered",
            "owner.delivered",
            "owner.order_failed",
            "event.summary",
            "friend.request",
            "birthday.friend",
        ] {
            assert_eq!(email_tier(k), Optional, "{k}");
            assert_ne!(category(k), Category::Account, "{k}：要能關閉");
        }
        for k in [
            "claim.confirmation",
            "friend.accepted",
            "item.reopened",
            "claim.cancelled_by_donor",
            "topup.expired",
            "wishlist.supported",
            "report.resolved",
            "support.replied",
        ] {
            assert_eq!(email_tier(k), InAppOnly, "{k}");
        }
        for k in [
            "claim.item_changed",
            "crowdfund.funded",
            "order.shipped",
            "owner.funded",
            "owner.shipped",
        ] {
            assert_eq!(email_tier(k), PushOnly, "{k}");
        }
    }
}
