pub mod access;
pub mod account;
pub mod admin;
pub mod audit_ctx;
pub mod auth;
pub mod auth_ext;
pub mod birthday;
pub mod blocks;
pub mod catalog;
pub mod cdn;
pub mod claims;
pub mod close_friends;
pub mod config;
pub mod contributions;
pub mod dashboard;
pub mod error;
pub mod finance;
pub mod friends;
pub mod gift_picks;
pub mod guest;
pub mod health;
pub mod idempotency;
pub mod identities;
pub mod inbox;
pub mod inspire;
pub mod interests;
pub mod notify;
pub mod notify_jobs;
pub mod onboarding;
pub mod orders;
pub mod org_admin;
pub mod org_audit;
pub mod org_members;
pub mod org_receipts;
pub mod org_sites;
pub mod orgs;
pub mod points;
pub mod profiles;
pub mod public;
pub mod push;
pub mod pwa_events;
pub mod ratelimit;
pub mod relief_events;
pub mod reports;
pub mod sealed;
pub mod security;
pub mod security_activity;
pub mod session;
pub mod share_views;
pub mod staff_db;
pub mod support;
mod support_guest;
pub mod support_requests;
mod support_thread;
pub mod topup;
pub mod uploads;
pub mod user_addresses;
pub mod user_dates;
pub mod user_links;
pub mod validate;
pub mod wallet;
pub mod wallet_ops;
pub mod wishlists;

use axum::{response::IntoResponse, Router};

/// system_flags.read_only 的程序內快取（每個寫入請求與 /public/status 都要讀）。
/// `config.micro_cache` 開時快取 1 秒；本程序經 admin 改旗標時立即失效，多實例時其他實例最多晚 1 秒生效。
pub mod flags {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    /// (失效世代, 快取值)。查詢前記下世代，寫回時世代已變就丟棄：
    /// 否則在 admin commit 前讀到舊值的請求，會在 `invalidate` 之後把舊值寫回、再撐 1 秒。
    static RO: Mutex<(u64, Option<(Instant, bool)>)> = Mutex::new((0, None));
    const TTL: Duration = Duration::from_secs(1);

    pub async fn read_only(pool: &sqlx::PgPool) -> Result<bool, sqlx::Error> {
        let cache = crate::config::get().micro_cache;
        let gen = {
            let g = RO.lock().unwrap();
            if let (true, Some((at, v))) = (cache, g.1) {
                if at.elapsed() < TTL {
                    return Ok(v);
                }
            }
            g.0
        };
        let v: Option<serde_json::Value> =
            sqlx::query_scalar("SELECT value FROM system_flags WHERE key = 'read_only'")
                .fetch_optional(pool)
                .await?;
        let v = v.and_then(|v| v.as_bool()) == Some(true);
        if cache {
            let mut g = RO.lock().unwrap();
            if g.0 == gen {
                g.1 = Some((Instant::now(), v));
            }
        }
        Ok(v)
    }

    /// admin 改 system_flags 並 commit 後呼叫：清掉快取，並讓失效前已開始的查詢不能寫回
    pub fn invalidate() {
        let mut g = RO.lock().unwrap();
        g.0 = g.0.wrapping_add(1);
        g.1 = None;
    }
}
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
}

/// 正式啟動用的 migrator。容許資料庫裡有本版不認得的較新 migration，才能回滾到舊映像；
/// 前提是 schema 保持向下相容。
pub fn migrator() -> sqlx::migrate::Migrator {
    let mut m = sqlx::migrate!("../../db/migrations");
    m.set_ignore_missing(true);
    m
}

/// Q11：搶同一列的交易（認捐、認捐點數、改捐助狀態）等鎖最多 2 秒；逾時 55P03 由 error.rs 轉 503 + Retry-After，
/// 不讓排隊的請求占著連線把連線池拖垮。遷移與背景工作不走這裡。
pub async fn begin_contended(pool: &PgPool) -> Result<points::Tx<'static>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// 各模組各自提供 `routes()`，在此合併；新增模組只動這一處。
pub fn app(state: AppState) -> Router {
    Router::new()
        .merge(health::routes())
        .nest(
            "/api/v1",
            Router::new()
                .merge(public::routes())
                .merge(share_views::routes())
                .merge(user_links::routes())
                .merge(user_addresses::routes())
                .merge(user_dates::routes())
                .merge(guest::routes())
                .merge(claims::routes())
                .merge(contributions::routes())
                .merge(wallet::routes())
                .merge(wallet_ops::routes())
                .merge(finance::routes())
                .merge(dashboard::routes())
                .merge(reports::routes())
                .merge(support_requests::routes())
                .merge(admin::routes())
                .merge(orders::routes())
                .merge(orgs::routes())
                .merge(org_admin::routes())
                .merge(org_audit::routes())
                .merge(org_members::routes())
                .merge(org_receipts::routes())
                .merge(relief_events::routes())
                .merge(org_sites::routes())
                .merge(account::routes())
                .merge(wishlists::routes())
                .merge(uploads::routes())
                .merge(auth::routes())
                .merge(security::routes())
                .merge(security_activity::routes())
                .merge(topup::routes())
                .merge(friends::routes())
                .merge(blocks::routes())
                .merge(close_friends::routes())
                .merge(inspire::routes())
                .merge(catalog::routes())
                .merge(profiles::routes())
                .merge(gift_picks::routes())
                .merge(inbox::routes())
                .merge(onboarding::routes())
                .merge(pwa_events::routes())
                .merge(push::routes()),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            read_only,
        ))
        .layer(axum::middleware::from_fn(orgs_gate))
        .layer(axum::middleware::from_fn(request_lang))
        .layer(cors())
        .layer(axum::middleware::map_response(problem_json))
        .layer(axum::middleware::map_response(security_headers))
        .layer(axum::middleware::from_fn(audit_ctx::middleware))
        .with_state(state)
}

/// F-18：所有回應加安全標頭；已自行設定者（如公開清單的 Cache-Control）不覆蓋。
async fn security_headers(mut res: axum::response::Response) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    let h = res.headers_mut();
    for (k, v) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        h.entry(k).or_insert(HeaderValue::from_static(v));
    }
    // CDN 防線：不是明確 public 的回應（受限清單、403/404、所有登入 API）再加 CDN 專用標頭。
    // Cloudflare-CDN-Cache-Control 只有 Cloudflare 讀、優先於 Cache-Control，可擋掉多數「忽略來源標頭」的快取規則設定。
    let public = h
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("public"));
    if !public {
        for k in ["cloudflare-cdn-cache-control", "cdn-cache-control"] {
            h.insert(k, HeaderValue::from_static("no-store"));
        }
    }
    res
}

/// F-12：框架層 rejection（text/plain 或無 content-type 的 4xx）改為 RFC 9457 problem+json；
/// 原始文字（可能含內部型別名）只寫 tracing debug，不回給客戶端。自家 problem+json 不動。
async fn problem_json(res: axum::response::Response) -> axum::response::Response {
    use axum::http::{header, HeaderValue, StatusCode};
    let st = res.status();
    let ct = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !st.is_client_error() || !(ct.is_empty() || ct.starts_with("text/plain")) {
        return res;
    }
    let (parts, body) = res.into_parts();
    let raw = axum::body::to_bytes(body, 4096).await.unwrap_or_default();
    tracing::debug!(status = st.as_u16(), rejection = %String::from_utf8_lossy(&raw), "framework rejection");
    let (code, title) = match st {
        StatusCode::NOT_FOUND => ("NOT_FOUND", "找不到資源"),
        StatusCode::METHOD_NOT_ALLOWED => ("METHOD_NOT_ALLOWED", "不支援的請求方法"),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => (
            "UNSUPPORTED_MEDIA_TYPE",
            "不支援的內容類型，請使用 application/json",
        ),
        StatusCode::PAYLOAD_TOO_LARGE => ("PAYLOAD_TOO_LARGE", "請求內容過大"),
        StatusCode::UNPROCESSABLE_ENTITY => ("VALIDATION_FAILED", "請求內容格式不正確"),
        _ => ("BAD_REQUEST", "請求格式不正確"),
    };
    let body = serde_json::json!({
        "type": format!("https://wishly.tw/problems/{}", code.to_lowercase().replace('_', "-")),
        "title": title, "status": st.as_u16(), "code": code, "detail": title,
    });
    let mut out = (st, axum::Json(body)).into_response();
    for (k, v) in parts.headers.iter() {
        if k != header::CONTENT_TYPE && k != header::CONTENT_LENGTH {
            out.headers_mut().append(k.clone(), v.clone());
        }
    }
    out.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    out
}

/// 前端（Pages）與 API 不同網域：只允許 APP_URL（+ NATIVE_ORIGINS 的 Tauri webview），並帶憑證。
fn cors() -> tower_http::cors::CorsLayer {
    use axum::http::{header, HeaderName, HeaderValue, Method};
    let cfg = config::get();
    let origins: Vec<HeaderValue> = std::iter::once(&cfg.app_url)
        .chain(cfg.native_origins.iter())
        .map(|o| o.parse().expect("APP_URL / NATIVE_ORIGINS"))
        .collect();
    tower_http::cors::CorsLayer::new()
        .allow_origin(origins)
        .allow_credentials(true)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-native-client"),
            HeaderName::from_static("x-guest-token"),
            HeaderName::from_static("x-support-token"),
            HeaderName::from_static("idempotency-key"),
        ])
        // 預檢結果讓瀏覽器快取 2 小時（Chrome 上限），否則帶自訂標頭 / JSON 的請求每次多一個 OPTIONS
        .max_age(std::time::Duration::from_secs(7200))
        // 跨網域前端要讀得到：重放標記與 429 / 503 的等待秒數
        .expose_headers([
            HeaderName::from_static("idempotency-replayed"),
            header::RETRY_AFTER,
            HeaderName::from_static("x-request-id"),
        ])
}

/// 依 Accept-Language 設定本請求的語言（OTP 信等匿名寄信用；前端 useApi 會帶目前介面語言）
async fn request_lang(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let lang = req
        .headers()
        .get(axum::http::header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(notify::Lang::parse)
        .unwrap_or_default();
    notify::REQUEST_LANG.scope(lang, next.run(req)).await
}

/// 公益組織 / 救災路由前綴（以路徑段比對，`/api/v1/orgs` 不含 `/api/v1/orgsfoo`）
const ORGS_PREFIXES: [&str; 8] = [
    "/api/v1/orgs",
    "/api/v1/org-invites",
    "/api/v1/relief-events",
    "/api/v1/public/relief-events",
    "/api/v1/public/orgs",
    "/api/v1/admin/orgs",
    "/api/v1/admin/permits",
    "/api/v1/admin/relief-events",
];

fn is_orgs_path(p: &str) -> bool {
    ORGS_PREFIXES.iter().any(|x| {
        p.strip_prefix(x)
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
    })
}

/// ORGS_ENABLED 關閉時，公益組織相關路由一律 404（不洩漏功能存在）
async fn orgs_gate(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !config::get().orgs_enabled && is_orgs_path(req.uri().path()) {
        return error::AppError::NotFound.into_response();
    }
    next.run(req).await
}

/// system_flags.read_only = true → 非安全方法回 503 READ_ONLY_MODE（退訂 POST 放行：保護性的使用者操作，且只寫退訂偏好；admin system-flags 與 notices（維護時要能發公告說明）、登出、登入與兩步驟驗證除外：否則 staff 登出後無法登入來關閉唯讀）
async fn read_only(
    axum::extract::State(st): axum::extract::State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{http::Method, response::IntoResponse};
    let p = req.uri().path();
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        || p.starts_with("/api/v1/admin/system-flags")
        || p.starts_with("/api/v1/admin/notices")
        || p.starts_with("/api/v1/auth/mfa/")
        || matches!(
            p,
            "/api/v1/auth/logout"
                | "/api/v1/auth/login"
                | "/api/v1/auth/otp/request"
                | "/api/v1/auth/otp/verify"
                | "/api/v1/public/support-requests/access"
                | "/api/v1/public/support-requests/access/exchange"
                | "/api/v1/unsubscribe"
        );
    if !safe {
        match flags::read_only(&st.pool).await {
            Ok(false) => {}
            Ok(true) => {
                return error::AppError::Problem {
                    status: 503,
                    code: "READ_ONLY_MODE",
                    detail: "系統維護中，稍後再試".into(),
                    errors: None,
                    retry_after: Some(60),
                }
                .into_response()
            }
            Err(e) => return error::AppError::Db(e).into_response(),
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod orgs_gate_tests {
    use super::is_orgs_path;

    #[test]
    fn gated_paths() {
        for p in [
            "/api/v1/orgs",
            "/api/v1/orgs/x/members",
            "/api/v1/org-invites/t/accept",
            "/api/v1/relief-events",
            "/api/v1/public/relief-events/a",
            "/api/v1/public/orgs/s",
            "/api/v1/admin/orgs/1",
            "/api/v1/admin/permits/1",
            "/api/v1/admin/relief-events/1",
        ] {
            assert!(is_orgs_path(p), "{p}");
        }
    }

    #[test]
    fn open_paths() {
        for p in [
            "/api/v1/orgsfoo",
            "/api/v1/organizations-x",
            "/api/v1/wishlists",
            "/api/v1/public/wishlists/x",
            "/api/v1/public/status",
            "/api/v1/me",
        ] {
            assert!(!is_orgs_path(p), "{p}");
        }
    }
}
