//! 最小 Postgres 固定視窗限流 + 每小時清除 task（idempotency_keys 24h、rate_limits / otp_challenges 2 天、login_failures 365 天）。
use crate::error::AppError;
use sqlx::PgPool;

/// 同一份 upsert；`$from` 為 `FROM w` 或附帶 `set_config` 的版本。ON CONFLICT 以後的文字兩者完全相同。
macro_rules! hit_sql {
    ($from:literal) => {
        concat!(
            "WITH w AS (SELECT to_timestamp(floor(extract(epoch FROM now()) / $2) * $2) AS s)
         INSERT INTO rate_limits (key, window_start, count) SELECT $1, w.s, 1 ",
            $from,
            "
         ON CONFLICT (key, window_start) DO UPDATE SET count = rate_limits.count + 1
         RETURNING count, GREATEST(1, ceil(extract(epoch FROM window_start + make_interval(secs => $2) - now()))::bigint)"
        )
    };
}
const HIT_SQL: &str = hit_sql!("FROM w");
/// 單一敘述的隱含交易以 set_config(..., true) 非同步 commit（同 share_views.rs）：不等 WAL fsync，
/// 主機當機時最近約 0.6 秒的計數可能遺失（無害）。只給 autocommit 路徑用；業務交易內的限流（claims / contributions
/// / 現金退款 / 支持品項）一律走 `check`，維持與業務寫入同步 commit。
const HIT_SQL_ASYNC: &str =
    hit_sql!("FROM w, (SELECT set_config('synchronous_commit', 'off', true)) lazy");

/// 計數 +1；回 Ok(true)=未超限，Ok(false)=超限（Err(secs) 以 allow_retry 取得）
async fn hit<'e>(
    pool: impl sqlx::PgExecutor<'e>,
    sql: &'static str,
    key: &str,
    limit: i32,
    window_secs: i64,
) -> Result<(bool, i64), AppError> {
    let (count, retry): (i32, i64) = sqlx::query_as(sql)
        .bind(key)
        .bind(window_secs as f64)
        .fetch_one(pool)
        .await?;
    Ok((count <= limit, retry))
}

fn verdict((ok, retry): (bool, i64)) -> Result<(), AppError> {
    if ok {
        return Ok(());
    }
    Err(AppError::Problem {
        status: 429,
        code: "RATE_LIMITED",
        detail: "請求過於頻繁，請稍後再試".into(),
        errors: None,
        retry_after: Some(retry as u64),
    })
}

/// 超限 → 429 RATE_LIMITED + Retry-After
pub async fn check<'e>(
    pool: impl sqlx::PgExecutor<'e>,
    key: &str,
    limit: i32,
    window_secs: i64,
) -> Result<(), AppError> {
    verdict(hit(pool, HIT_SQL, key, limit, window_secs).await?)
}

/// `check` 的連線池（autocommit）版本，非同步 commit；交易內請用 `check`。
pub async fn check_pool(
    pool: &sqlx::PgPool,
    key: &str,
    limit: i32,
    window_secs: i64,
) -> Result<(), AppError> {
    verdict(hit(pool, HIT_SQL_ASYNC, key, limit, window_secs).await?)
}

/// 真正的滑動冷卻：距上一次通過不足 `gap_secs` 就回 429。固定視窗（`check`）以 epoch 對齊，
/// 兩次請求跨過視窗邊界時會各算一次而都通過，無法保證「N 秒間隔」。
/// 以 advisory lock 串行化同一鍵的並行請求；通過時以 now() 為 window_start 記一列（沿用 2 天清除）。
pub async fn cooldown(pool: &sqlx::PgPool, key: &str, gap_secs: i64) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("cooldown:{key}"))
        .execute(&mut *tx)
        .await?;
    let wait: Option<i64> = sqlx::query_scalar(
        "SELECT ceil(extract(epoch FROM max(window_start) + make_interval(secs => $2) - now()))::bigint
           FROM rate_limits WHERE key = $1 AND window_start > now() - make_interval(secs => $2)",
    )
    .bind(key)
    .bind(gap_secs as f64)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(retry) = wait {
        return verdict((false, retry.max(1)));
    }
    sqlx::query("INSERT INTO rate_limits (key, window_start, count) VALUES ($1, now(), 1)")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 不報錯版本：超限回 false（用於「超限就略過副作用」，如不寄信）
pub async fn allow<'e>(
    pool: impl sqlx::PgExecutor<'e>,
    key: &str,
    limit: i32,
    window_secs: i64,
) -> Result<bool, AppError> {
    Ok(hit(pool, HIT_SQL, key, limit, window_secs).await?.0)
}

/// `allow` 的連線池（autocommit）版本，非同步 commit。
pub async fn allow_pool(
    pool: &sqlx::PgPool,
    key: &str,
    limit: i32,
    window_secs: i64,
) -> Result<bool, AppError> {
    Ok(hit(pool, HIT_SQL_ASYNC, key, limit, window_secs).await?.0)
}

/// 限流 key 用的 IP：IPv6 取 /64（單一用戶端通常握有整個 /64，逐位址計數形同沒限流）。
/// 只用於限流；稽核、sessions.ip 與 Turnstile 仍用完整 IP。非 IP（"unknown"）原樣回傳。
pub fn ip_key(ip: &str) -> String {
    let Ok(addr) = ip.parse::<std::net::IpAddr>() else {
        return ip.to_string();
    };
    // IPv4-mapped（雙堆疊 socket）要先還原，否則所有 IPv4 訪客會共用同一個 /64 鍵
    match addr.to_canonical() {
        std::net::IpAddr::V4(v) => v.to_string(),
        std::net::IpAddr::V6(v) => format!("{:x}/64", u128::from(v) >> 64),
    }
}

/// 程序內固定視窗限流（不寫 DB）：只用於「超限就略過副作用」的高頻、低風險場景（分享頁瀏覽紀錄）。
/// 與 `allow` 同口徑（視窗起點對齊 epoch），但計數只在本程序：重啟歸零、多實例時各算各的。
/// 低規主機上每次瀏覽省下兩次 upsert（與其 WAL、索引與 autovacuum 成本），IP 也不再落到 rate_limits。
pub fn allow_local(key: &str, limit: u32, window_secs: u64) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static M: Mutex<Option<HashMap<String, (u64, u32)>>> = Mutex::new(None);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let win = now / window_secs.max(1);
    let mut g = M.lock().unwrap();
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() > 100_000 {
        m.retain(|_, (w, _)| *w == win); // 鍵含 IP，舊視窗的直接丟掉
    }
    let e = m.entry(key.to_string()).or_insert((win, 0));
    if e.0 != win {
        *e = (win, 0);
    }
    e.1 = e.1.saturating_add(1);
    e.1 <= limit
}

/// 檢舉保留政策：結案後只清快照與檢舉者描述（列本身留著，統計 / 處置紀錄靠 status、reason、時間）。
/// 待處理一律不清（審查需要，也避免刪帳號規避）。結案後：personal_info 或對象已不存在（帳號刪除、清單封存 / 刪除）7 天、
/// 駁回 30 天、已處置 365 天。帳號刪除時另於 account.rs 立即清掉已結案的。只動 status <> 'open' 的列，與結案路徑（只改 open 列）不重疊、不互鎖。
pub const REPORT_RETENTION_SQL: &str = "UPDATE content_reports r SET snapshot = NULL, detail = NULL
     WHERE r.status <> 'open' AND (r.snapshot IS NOT NULL OR r.detail IS NOT NULL)
       AND r.handled_at < now() - CASE
         WHEN r.reason = 'personal_info'
           OR EXISTS (SELECT 1 FROM users u WHERE u.id = r.reported_user_id AND u.deleted_at IS NOT NULL)
           OR EXISTS (SELECT 1 FROM wishlists w LEFT JOIN users o ON o.id = w.owner_id WHERE w.id = r.wishlist_id
                        AND (w.deleted_at IS NOT NULL OR w.status = 'archived' OR (w.org_id IS NULL AND o.deleted_at IS NOT NULL)))
           THEN interval '7 days'
         WHEN r.status = 'dismissed' THEN interval '30 days'
         ELSE interval '365 days' END";

pub async fn cleanup(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM idempotency_keys WHERE created_at < now() - interval '24 hours'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM native_auth_codes WHERE expires_at < now()")
        .execute(pool)
        .await?;
    // 過期或撤銷的 session 保留 30 天供裝置列表/稽核對照後清除
    sqlx::query("DELETE FROM sessions WHERE expires_at < now() - interval '30 days'")
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM rate_limits WHERE window_start < now() - interval '2 days'")
        .execute(pool)
        .await?;
    // OTP 挑戰最長只回看 1 小時（發送上限與嘗試次數），效期 10 分鐘；含待設定的密碼雜湊，不久留
    sqlx::query("DELETE FROM otp_challenges WHERE created_at < now() - interval '2 days'")
        .execute(pool)
        .await?;
    // 鎖定只看 15 分鐘內，但營運分析最長查 365 天；超出分析範圍的紀錄才清除
    // 被取消而未定案的登入預約到期後不再計入，一併清掉
    sqlx::query("DELETE FROM login_failures WHERE created_at < now() - interval '365 days' OR pending_until < now() - interval '1 hour'")
        .execute(pool)
        .await?;
    // 每日活躍紀錄只留 400 天
    sqlx::query(
        "DELETE FROM user_activity_days WHERE day < (now() AT TIME ZONE 'Asia/Taipei')::date - 400",
    )
    .execute(pool)
    .await?;
    sqlx::query(REPORT_RETENTION_SQL).execute(pool).await?;
    // 邀請連結過期或撤銷滿 30 天後刪除（附清單的邀請不再互相撤銷，列數會累積）
    sqlx::query("DELETE FROM friend_invites WHERE LEAST(expires_at, COALESCE(revoked_at, expires_at)) < now() - interval '30 days'")
        .execute(pool)
        .await?;
    // 客服工單（含未登入者的 Email）結案一年後刪除；open 不清
    sqlx::query("DELETE FROM support_requests WHERE status = 'closed' AND handled_at < now() - interval '365 days'")
        .execute(pool)
        .await?;
    // 稽核保留政策：只有「內容編輯」類一年後清除；金流、安全、刪除、封存、地址異動、營運操作永久保留。
    // audit_logs 有只增不改的 trigger，須在同一交易內以 wishly.audit_purge 開啟 DELETE 例外。
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('wishly.audit_purge','on',true)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM audit_logs WHERE created_at < now() - interval '365 days' AND action IN ('wishlist.create','wishlist.update','item.create','item.update','item.reorder','wishlist.allowed_users.update')")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// 每 5 分鐘釋放逾期捐助；每 12 個 tick（1 小時）清除過期資料
pub fn spawn_cleanup(pool: PgPool) {
    tokio::spawn(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(300));
        let mut n = 0u32;
        loop {
            t.tick().await;
            // 先關到期清單（給捐助結束寬限），再釋放逾期捐助
            if let Err(e) = crate::wishlists::close_due(&pool).await {
                tracing::error!(error=%e, "close_due");
            }
            if let Err(e) = crate::claims::expire_due(&pool).await {
                tracing::error!(error=%e, "expire_due");
            }
            if let Err(e) = crate::wishlists::remind_closing(&pool).await {
                tracing::error!(error=%e, "remind_closing");
            }
            if let Err(e) = crate::contributions::tick_funding(&pool).await {
                tracing::error!(error=?e, "tick_funding");
            }
            if n.is_multiple_of(12) {
                if let Err(e) = crate::birthday::birthday_tick(&pool).await {
                    tracing::error!(error=%e, "birthday_tick");
                }
                // 沒有 metrics 系統：連線數與被拒次數寫進 log；被拒數持續大於 0 就要調整上限
                let (public, public_rejected) = crate::dashboard::sse_stats();
                let (inbox, inbox_rejected) = crate::inbox::stream_stats();
                if public_rejected + inbox_rejected > 0 {
                    tracing::warn!(
                        public,
                        public_rejected,
                        inbox,
                        inbox_rejected,
                        "sse connections rejected"
                    );
                } else {
                    tracing::info!(public, inbox, "sse connections");
                }
                if let Err(e) = crate::notify_jobs::event_summary_tick(&pool).await {
                    tracing::error!(error=%e, "event_summary_tick");
                }
                // 台北 09:00 那一小時才彙總，寄送時間才固定；待辦數也才是當下的
                if chrono::Timelike::hour(&(chrono::Utc::now() + chrono::Duration::hours(8))) == 9 {
                    if let Err(e) = crate::notify_jobs::staff_digest_tick(&pool).await {
                        tracing::error!(error=%e, "staff_digest_tick");
                    }
                }
                if let Err(e) = cleanup(&pool).await {
                    tracing::error!(error=%e, "cleanup");
                }
            }
            n = n.wrapping_add(1);
        }
    });
}

/// 連線對端位址（需 into_make_service_with_connect_info；測試 oneshot 時為 None）
/// 客戶端 IP（依 TRUSTED_PROXY：預設連線對端，cloudflare 時信任 CF-Connecting-IP；從不信任 X-Forwarded-For）
pub struct Peer(pub String);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Peer(crate::config::client_ip(parts, crate::config::get())))
    }
}

#[cfg(test)]
mod local_tests {
    use super::{allow_local, ip_key};

    #[test]
    fn ipv6_keyed_by_64() {
        assert_eq!(ip_key("2001:db8:1:2::1"), ip_key("2001:db8:1:2:ffff::9"));
        assert_ne!(ip_key("2001:db8:1:2::1"), ip_key("2001:db8:1:3::1"));
        assert_eq!(ip_key("1.2.3.4"), "1.2.3.4");
        assert_eq!(ip_key("::ffff:1.2.3.4"), "1.2.3.4");
        assert_eq!(ip_key("unknown"), "unknown");
    }

    #[test]
    fn allow_local_counts_per_key() {
        // 視窗 1 天：測試期間不會跨視窗
        let k = format!("t:{}", uuid::Uuid::new_v4());
        assert!((0..3).all(|_| allow_local(&k, 3, 86_400)));
        assert!(!allow_local(&k, 3, 86_400));
        assert!(allow_local(&format!("{k}:other"), 3, 86_400));
    }
}
