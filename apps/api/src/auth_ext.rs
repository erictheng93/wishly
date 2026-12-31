//! 密碼登入（註冊 / 登入 / 重設）與 Google OIDC。Session 簽發、OTP、identity 連結都沿用 auth.rs。
use crate::{
    auth::{consume_otp, env, issue_otp, norm_email, session_response, upsert_identity_in_tx},
    error::AppError,
    AppState,
};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/auth/register", post(register))
        .route("/auth/register/verify", post(register_verify))
        .route("/auth/login", post(login))
        .route("/auth/password/reset/request", post(reset_request))
        .route("/auth/password/reset/confirm", post(reset_confirm))
}

// ---------- 密碼 ----------
pub(crate) fn hash_pw(p: &str) -> Result<String, AppError> {
    Argon2::default()
        .hash_password(p.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| {
            tracing::error!(error = %e, "argon2 hash");
            AppError::problem(500, "INTERNAL_ERROR", "系統錯誤")
        })
}
pub(crate) fn verify_pw(p: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(p.as_bytes(), &h).is_ok())
}
/// 帳號不存在時也驗一次，讓回應時間與「密碼錯誤」相近。
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| hash_pw("dummy-password-for-timing").unwrap());

pub(crate) fn check_pw(p: &str) -> Result<(), AppError> {
    if (8..=128).contains(&p.chars().count()) {
        Ok(())
    } else {
        Err(AppError::invalid(
            "/password",
            "RANGE",
            "密碼長度須為 8–128 字元",
        ))
    }
}
/// 全程序共用的 Argon2 併發上限（每次約 19 MiB），記憶體上界約 permits × 19 MiB。
static ARGON_SEM: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| {
    let n = std::thread::available_parallelism().map_or(4, |n| n.get() * 2);
    tokio::sync::Semaphore::new(n.clamp(2, 16))
});

/// 所有 Argon2 雜湊 / 驗證都經此：取不到名額（等待 2 秒）回 503 BUSY。
pub(crate) async fn argon_run<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    let busy = || AppError::problem(503, "BUSY", "系統忙碌，請稍後再試");
    let permit = tokio::time::timeout(std::time::Duration::from_secs(2), ARGON_SEM.acquire())
        .await
        .map_err(|_| busy())?
        .map_err(|_| busy())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(|_| AppError::problem(500, "INTERNAL_ERROR", "系統錯誤"))
}

pub(crate) async fn hash_blocking(p: String) -> Result<String, AppError> {
    argon_run(move || hash_pw(&p)).await?
}

#[derive(Deserialize)]
struct RegisterReq {
    email: String,
    password: String,
    display_name: String,
    turnstile_token: Option<String>,
}

async fn register(
    State(st): State<AppState>,
    crate::ratelimit::Peer(ip): crate::ratelimit::Peer,
    Json(r): Json<RegisterReq>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    crate::ratelimit::check_pool(
        &st.pool,
        &format!("otp_req:{}", crate::ratelimit::ip_key(&ip)),
        20,
        3600,
    )
    .await?;
    let email = norm_email(&r.email)?;
    check_pw(&r.password)?;
    let name = r.display_name.trim();
    if !(1..=50).contains(&name.chars().count()) {
        return Err(AppError::invalid(
            "/display_name",
            "RANGE",
            "暱稱長度須為 1–50 字",
        ));
    }
    // 不論 email 是否已註冊都回 202（不洩漏帳號存在）；已有密碼者在 verify 時才拒絕
    let h = hash_blocking(r.password).await?;
    crate::auth::otp_gate(
        &st.pool,
        "register",
        &email,
        &ip,
        r.turnstile_token.as_deref(),
    )
    .await?;
    let id = issue_otp(&st.pool, &email, "register", Some(&h), Some(name)).await?;
    Ok(crate::auth::otp_accepted(id))
}

#[derive(Deserialize)]
struct CodeReq {
    email: String,
    code: String,
    challenge_id: Option<uuid::Uuid>,
}

async fn register_verify(
    State(st): State<AppState>,
    crate::ratelimit::Peer(ip): crate::ratelimit::Peer,
    headers: HeaderMap,
    Json(r): Json<CodeReq>,
) -> Result<Response, AppError> {
    crate::ratelimit::check_pool(
        &st.pool,
        &format!("otp_ver:{}", crate::ratelimit::ip_key(&ip)),
        30,
        3600,
    )
    .await?;
    let email = norm_email(&r.email)?;
    let (pw, name) = consume_otp(&st.pool, &email, &r.code, "register", r.challenge_id).await?;
    let (Some(pw), Some(name)) = (pw, name) else {
        return Err(crate::auth::otp_invalid());
    };
    let mut tx = st.pool.begin().await?;
    let (uid, is_new) =
        upsert_identity_in_tx(&mut tx, "email", &email, Some(&email), &name).await?;
    let updated = sqlx::query("UPDATE auth_identities SET password_hash=$2 WHERE provider='email' AND provider_uid=$1 AND password_hash IS NULL")
        .bind(&email).bind(pw).execute(&mut *tx).await?;
    if updated.rows_affected() != 1 {
        return Err(AppError::problem(
            409,
            "EMAIL_EXISTS",
            "此 Email 已註冊，請直接登入或使用忘記密碼。",
        ));
    }
    tx.commit().await?;
    session_response(&st.pool, &headers, &ip, "register", uid, is_new, None).await
}

pub(crate) fn bad_credentials() -> AppError {
    AppError::problem(401, "INVALID_CREDENTIALS", "Email 或密碼錯誤")
}

#[derive(Deserialize)]
struct LoginReq {
    email: String,
    password: String,
    turnstile_token: Option<String>,
}

/// 計入鎖定的紀錄：未清除，且是已確定的失敗或仍在有效期的預約（驗證中的嘗試）。
async fn login_failure_counts<'e>(
    db: impl sqlx::PgExecutor<'e>,
    email: &str,
    ip: &str,
) -> Result<(i64, i64, i64), AppError> {
    Ok(sqlx::query_as(
        "SELECT count(*) FILTER (WHERE email=$1 AND ip=$2), count(*) FILTER (WHERE email=$1), count(*) FILTER (WHERE ip=$2) FROM login_failures
         WHERE created_at > now() - interval '15 minutes' AND cleared_at IS NULL AND (pending_until IS NULL OR pending_until > now())
           AND (email=$1 OR ip=$2)")
        .bind(email).bind(ip).fetch_one(db).await?)
}

fn login_locked((by_pair, by_email, by_ip): (i64, i64, i64)) -> bool {
    by_pair >= 5 || by_email >= 20 || by_ip >= 30
}

fn login_needs_captcha((_, by_email, by_ip): (i64, i64, i64)) -> bool {
    by_ip >= 3 || by_email >= 3
}

// IP 見 config::client_ip（TRUSTED_PROXY）。15 分鐘內失敗：同 (email, IP) 5 次即鎖（主要）；
// 同 email 跨 IP 合計 20 次即鎖（防分散式暴力的上限）；同 IP 30 次即鎖。
// 取捨：攻擊者單一 IP 只能鎖自己那組 (email, IP)，無法鎖死受害者在別的 IP 的登入；
// 要鎖死他人需 20 次分散失敗（成本較高），且受害者重設密碼 / 成功登入即清除該 email 的紀錄。
// 撞庫（每帳號只試一兩次、輪換 IP）碰不到上述門檻：同 IP 或同 email 已失敗 3 次、
// 或全站 15 分鐘內登入嘗試超過 300 次，就要先過 Turnstile（在 argon2 之前，省 CPU）。
async fn login(
    State(st): State<AppState>,
    parts: axum::http::request::Parts,
    Json(r): Json<LoginReq>,
) -> Result<Response, AppError> {
    let email = r.email.trim().to_lowercase();
    // 超長 email 不可能是帳號：在任何寫入前擋下（login_failures 保留一年）
    if email.len() > 254 {
        return Err(bad_credentials());
    }
    let headers = parts.headers.clone();
    let ip = crate::config::client_ip(&parts, crate::config::get());
    // 鎖定與計數用（IPv6 /64）；Turnstile、session 與稽核仍用完整 IP
    let ip_key = crate::ratelimit::ip_key(&ip);
    // 已鎖定的流量只讀，不寫入失敗紀錄或全站計數
    let counts = login_failure_counts(&st.pool, &email, &ip_key).await?;
    if login_locked(counts) {
        return Err(crate::auth::rate_limited(300));
    }
    let busy_site = !crate::ratelimit::allow_pool(&st.pool, "login_global", 300, 900).await?;
    let captcha = login_needs_captcha(counts) || busy_site;
    if captcha {
        crate::auth::require_captcha(r.turnstile_token.as_deref(), &ip).await?;
    }
    let row: Option<(uuid::Uuid, Option<String>)> = sqlx::query_as(
        "SELECT i.user_id, i.password_hash FROM auth_identities i JOIN users u ON u.id=i.user_id
         WHERE i.provider='email' AND i.provider_uid=$1 AND u.deleted_at IS NULL",
    )
    .bind(&email)
    .fetch_optional(&st.pool)
    .await?;
    let (uid, hash) = match row {
        Some((u, h)) => (Some(u), h),
        None => (None, None),
    };
    // 預約一個嘗試名額：短交易內鎖 email → IP 後重新計數再寫入，最後一個名額只會給一個請求。
    // 交易在 Turnstile / Argon2 前就提交，登入不會在慢工作期間佔住連線。
    // 請求中途被取消時預約 30 秒後失效，不再計入鎖定，也不算進分析。
    let fid: i64 = {
        let mut tx = crate::begin_contended(&st.pool).await?;
        for (namespace, key) in [("login_email", &email), ("login_ip", &ip_key)] {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
                .bind(namespace)
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        let counts = login_failure_counts(&mut *tx, &email, &ip_key).await?;
        if login_locked(counts) {
            return Err(crate::auth::rate_limited(300));
        }
        if login_needs_captcha(counts) && !captcha {
            // 併發請求在預檢後才越過軟門檻：不帶 token 驗證只做本地判斷（不連外），要求客戶端帶 token 重送
            crate::auth::require_captcha(None, &ip).await?;
        }
        let fid = sqlx::query_scalar(
            "INSERT INTO login_failures (email, ip, pending_until) VALUES ($1,$2, now() + interval '30 seconds') RETURNING id",
        )
        .bind(&email)
        .bind(&ip_key)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        fid
    };
    let pw = r.password;
    let verified_hash = hash.clone();
    let verified = argon_run(move || {
        let real = hash.as_deref();
        let good = verify_pw(&pw, real.unwrap_or(&DUMMY_HASH)); // 無帳號 / 無密碼也跑一次
        good && real.is_some() && pw.chars().count() <= 128
    })
    .await;
    let ok = match verified {
        Ok(v) => v,
        Err(e) => {
            // 系統忙碌不算使用者的失敗嘗試
            sqlx::query("DELETE FROM login_failures WHERE id=$1")
                .bind(fid)
                .execute(&st.pool)
                .await?;
            return Err(e);
        }
    };
    let Some(uid) = uid.filter(|_| ok) else {
        sqlx::query("UPDATE login_failures SET pending_until=NULL WHERE id=$1")
            .bind(fid)
            .execute(&st.pool)
            .await?;
        return Err(bad_credentials());
    };
    // 這次成功不是失敗，刪掉自己的預約；先前的失敗只標記清除，留給後台分析
    sqlx::query("WITH me AS (DELETE FROM login_failures WHERE id=$2) UPDATE login_failures SET cleared_at=now() WHERE email=$1 AND id<>$2 AND cleared_at IS NULL")
        .bind(&email)
        .bind(fid)
        .execute(&st.pool)
        .await?;
    session_response(
        &st.pool,
        &headers,
        &ip,
        "password",
        uid,
        false,
        verified_hash.as_deref(),
    )
    .await
}

#[derive(Deserialize)]
struct ResetReq {
    email: String,
    turnstile_token: Option<String>,
}

async fn reset_request(
    State(st): State<AppState>,
    crate::ratelimit::Peer(ip): crate::ratelimit::Peer,
    Json(r): Json<ResetReq>,
) -> Result<(StatusCode, Json<Value>), AppError> {
    crate::ratelimit::check_pool(
        &st.pool,
        &format!("otp_req:{}", crate::ratelimit::ip_key(&ip)),
        20,
        3600,
    )
    .await?;
    let email = norm_email(&r.email)?;
    crate::auth::otp_gate(&st.pool, "reset", &email, &ip, r.turnstile_token.as_deref()).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE email=$1 AND deleted_at IS NULL AND blocked_at IS NULL)",
    )
    .bind(&email)
    .fetch_one(&st.pool)
    .await?;
    // 帳號不存在、已停權或被限流時回隨機 id，回應形狀不變，維持不洩漏帳號
    let mut id = uuid::Uuid::new_v4();
    if exists {
        match issue_otp(&st.pool, &email, "reset", None, None).await {
            Ok(real) => id = real,
            Err(AppError::Problem { status: 429, .. }) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(crate::auth::otp_accepted(id))
}

#[derive(Deserialize)]
struct ResetConfirm {
    email: String,
    code: String,
    challenge_id: Option<uuid::Uuid>,
    new_password: String,
}

async fn reset_confirm(
    State(st): State<AppState>,
    crate::ratelimit::Peer(ip): crate::ratelimit::Peer,
    Json(r): Json<ResetConfirm>,
) -> Result<StatusCode, AppError> {
    crate::ratelimit::check_pool(
        &st.pool,
        &format!("otp_ver:{}", crate::ratelimit::ip_key(&ip)),
        30,
        3600,
    )
    .await?;
    let email = norm_email(&r.email)?;
    check_pw(&r.new_password)?;
    consume_otp(&st.pool, &email, &r.code, "reset", r.challenge_id).await?;
    let uid: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email=$1 AND deleted_at IS NULL")
            .bind(&email)
            .fetch_optional(&st.pool)
            .await?
            .ok_or_else(|| {
                AppError::problem(400, "OTP_INVALID", "驗證碼錯誤或已過期，請重新取得。")
            })?;
    let h = hash_blocking(r.new_password).await?;
    let mut tx = st.pool.begin().await?;
    crate::identities::lock_identity(&mut tx, "email", &email, Some(&email)).await?;
    // 雜湊期間可能已解除／更換 email；鎖住原帳號並重新核對，不得改到新持有者。
    let blocked: bool = sqlx::query_scalar("SELECT blocked_at IS NOT NULL FROM users WHERE id=$1 AND email=$2 AND deleted_at IS NULL FOR UPDATE")
        .bind(uid).bind(&email).fetch_optional(&mut *tx).await?.ok_or_else(crate::auth::otp_invalid)?;
    if blocked {
        return Err(AppError::problem(
            403,
            "ACCOUNT_BLOCKED",
            "帳號已停權，請聯絡客服",
        ));
    }
    let identity: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM auth_identities WHERE provider='email' AND provider_uid=$1",
    )
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;
    if identity.is_some_and(|id| id != uid) {
        return Err(crate::identities::in_use());
    }
    sqlx::query("INSERT INTO auth_identities (user_id,provider,provider_uid,email,password_hash) VALUES ($1,'email',$2,$2,$3)
                 ON CONFLICT (provider,provider_uid) DO UPDATE SET password_hash=EXCLUDED.password_hash WHERE auth_identities.user_id=EXCLUDED.user_id")
        .bind(uid).bind(&email).bind(&h).execute(&mut *tx).await?;
    if identity.is_none() {
        crate::identities::notify(&mut tx, uid, "auth.identity_linked", "email", Some(&email))
            .await?;
    } else {
        crate::identities::notify(&mut tx, uid, "auth.password_changed", "email", Some(&email))
            .await?;
    }
    crate::security::audit(
        &mut *tx,
        uid,
        "auth.password_reset",
        "users",
        uid,
        crate::security::inet(&ip).as_deref(),
        json!({}),
    )
    .await?;
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE user_id=$1 AND revoked_at IS NULL")
        .bind(uid)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE login_failures SET cleared_at=now() WHERE email=$1 AND cleared_at IS NULL")
        .bind(&email)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- Google OIDC ----------
pub struct GoogleCfg {
    pub auth_url: String,
    token_url: String,
    jwks_url: String,
    issuers: Vec<String>,
    pub client_id: String,
    secret: String,
    pub redirect_uri: String,
}
/// 環境變數存在且非空才算已設定（空字串視為未設定）
pub(crate) fn nonempty(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

impl GoogleCfg {
    pub fn from_env() -> Option<GoogleCfg> {
        Some(GoogleCfg {
            client_id: nonempty("GOOGLE_CLIENT_ID")?,
            secret: nonempty("GOOGLE_CLIENT_SECRET")?,
            redirect_uri: env(
                "GOOGLE_REDIRECT_URI",
                "http://localhost:8080/api/v1/auth/oauth/google/callback",
            ),
            auth_url: env(
                "GOOGLE_AUTH_URL",
                "https://accounts.google.com/o/oauth2/v2/auth",
            ),
            token_url: env("GOOGLE_TOKEN_URL", "https://oauth2.googleapis.com/token"),
            jwks_url: env(
                "GOOGLE_JWKS_URL",
                "https://www.googleapis.com/oauth2/v3/certs",
            ),
            issuers: match std::env::var("GOOGLE_ISSUER") {
                Ok(i) if !i.is_empty() => vec![i],
                _ => vec![
                    "https://accounts.google.com".into(),
                    "accounts.google.com".into(),
                ],
            },
        })
    }
}
pub struct GoogleIdentity {
    pub sub: String,
    pub email: Option<String>,
    pub name: String,
    pub picture: Option<String>,
}

struct CachedJwks {
    url: String,
    keys: JwkSet,
    expires: std::time::Instant,
    unknown_refresh: Option<std::time::Instant>,
}
static JWKS: LazyLock<tokio::sync::Mutex<Option<CachedJwks>>> =
    LazyLock::new(|| tokio::sync::Mutex::new(None));

fn key_from(keys: &JwkSet, kid: &str) -> Option<DecodingKey> {
    keys.find(kid).and_then(|k| DecodingKey::from_jwk(k).ok())
}

async fn google_key(
    client: &reqwest::Client,
    url: &str,
    kid: &str,
) -> Result<Option<DecodingKey>, reqwest::Error> {
    // 單一 Google 端點共用抓取；未知 kid 至多每 30 秒觸發一次額外更新，防止偽造 kid 打爆上游。
    let mut cache = JWKS.lock().await;
    let now = std::time::Instant::now();
    let mut unknown_refresh = None;
    if let Some(cached) = cache.as_ref().filter(|c| c.url == url && c.expires > now) {
        if let Some(key) = key_from(&cached.keys, kid) {
            return Ok(Some(key));
        }
        if cached
            .unknown_refresh
            .is_some_and(|t| now.duration_since(t).as_secs() < 30)
        {
            return Ok(None);
        }
        unknown_refresh = Some(now);
    }
    let response = client.get(url).send().await?.error_for_status()?;
    let directives = response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let directives: Vec<_> = directives.split(',').map(str::trim).collect();
    let ttl = if directives
        .iter()
        .any(|d| d.eq_ignore_ascii_case("no-store") || d.eq_ignore_ascii_case("no-cache"))
    {
        0
    } else {
        directives
            .iter()
            .find_map(|d| {
                let (name, value) = d.split_once('=')?;
                name.trim()
                    .eq_ignore_ascii_case("max-age")
                    .then(|| value.trim().trim_matches('"').parse::<u64>().ok())
                    .flatten()
            })
            .unwrap_or(300)
            .min(86400)
    };
    let age = response
        .headers()
        .get(reqwest::header::AGE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let keys: JwkSet = response.json().await?;
    let key = key_from(&keys, kid);
    *cache = Some(CachedJwks {
        url: url.into(),
        keys,
        expires: now + std::time::Duration::from_secs(ttl.saturating_sub(age)),
        unknown_refresh,
    });
    Ok(key)
}

/// code 換 token → 驗 id_token。Ok(None) = id_token 不合法；Err = 供應商端點故障（502）。
pub async fn google_identity(
    code: &str,
    verifier: &str,
) -> Result<Option<GoogleIdentity>, AppError> {
    let cfg = GoogleCfg::from_env()
        .ok_or_else(|| AppError::problem(502, "OAUTH_PROVIDER_ERROR", "Google 登入尚未設定"))?;
    let bad = |e: String| {
        tracing::error!(error = %e, "google oauth");
        AppError::problem(502, "OAUTH_PROVIDER_ERROR", "Google 登入暫時無法使用")
    };
    let c = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| bad(e.to_string()))?;
    let tok: Value = c
        .post(&cfg.token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &cfg.redirect_uri),
            ("client_id", &cfg.client_id),
            ("client_secret", &cfg.secret),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| bad(e.to_string()))?
        .json()
        .await
        .map_err(|e| bad(e.to_string()))?;
    let idt = tok["id_token"]
        .as_str()
        .ok_or_else(|| bad("no id_token".into()))?;
    let Ok(Some(kid)) = decode_header(idt).map(|h| h.kid) else {
        return Ok(None);
    };
    let Some(key) = google_key(&c, &cfg.jwks_url, &kid)
        .await
        .map_err(|e| bad(e.to_string()))?
    else {
        return Ok(None);
    };
    let mut v = Validation::new(Algorithm::RS256);
    v.set_audience(&[&cfg.client_id]);
    v.set_issuer(&cfg.issuers);
    v.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    let Ok(d) = decode::<Value>(idt, &key, &v) else {
        return Ok(None);
    };
    let cl = d.claims;
    let Some(sub) = cl["sub"].as_str().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let verified = cl["email_verified"].as_bool() == Some(true)
        || cl["email_verified"].as_str() == Some("true");
    let email = cl["email"]
        .as_str()
        .filter(|_| verified)
        .and_then(|e| norm_email(e).ok());
    let name = cl["name"]
        .as_str()
        .or_else(|| email.as_deref().and_then(|e| e.split('@').next()))
        .unwrap_or("Google 使用者")
        .to_string();
    Ok(Some(GoogleIdentity {
        sub: sub.to_string(),
        email,
        name,
        picture: cl["picture"].as_str().map(String::from),
    }))
}

#[cfg(test)]
mod argon_tests {
    use super::{argon_run, AppError, ARGON_SEM};
    use std::time::Duration;

    // 兩個測試都會佔用全域 ARGON_SEM，同一個測試程序內要排隊
    static SEM_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// 等 Argon2 名額時不得佔住資料庫連線或開著交易：連線池只有 10 條，登入尖峰不能拖垮其他 API。
    #[sqlx::test(migrations = "../../db/migrations")]
    async fn login_holds_no_db_connection_while_waiting_for_argon(pool: sqlx::PgPool) {
        use tower::ServiceExt;
        let _serial = SEM_TESTS.lock().await;
        let held = ARGON_SEM
            .acquire_many(ARGON_SEM.available_permits() as u32)
            .await
            .unwrap();
        let app = crate::app(crate::AppState { pool: pool.clone() });
        let req = axum::http::Request::post("/api/v1/auth/login")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                r#"{"email":"slow@example.com","password":"bad-password"}"#,
            ))
            .unwrap();
        let login = tokio::spawn(app.oneshot(req));
        let mut reserved = false;
        for _ in 0..100 {
            reserved = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM login_failures WHERE pending_until IS NOT NULL)",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if reserved {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(reserved, "登入應先提交預約再等待 Argon2");
        // commit 後資料列已可見，但後端要送出 ReadyForQuery 才清 xact_start，短暫輪詢避開這個空檔；
        // 真的在等 Argon2 時持有交易會一直是 1（名額仍被 held 佔住）。
        let mut open_tx = -1i64;
        for _ in 0..50 {
            open_tx = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid() AND xact_start IS NOT NULL",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if open_tx == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(open_tx, 0, "等 Argon2 期間不得開著交易");
        drop(held);
        let res = login.await.unwrap().unwrap();
        assert_eq!(res.status(), axum::http::StatusCode::UNAUTHORIZED);
        let settled: i64 =
            sqlx::query_scalar("SELECT count(*) FROM login_failures WHERE pending_until IS NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(settled, 1, "密碼錯誤定案為一筆失敗");
    }

    #[tokio::test]
    async fn cancellation_keeps_argon_permit_until_blocking_job_finishes() {
        let _serial = SEM_TESTS.lock().await;
        assert_eq!(argon_run(|| 7).await.unwrap(), 7);
        assert!(matches!(
            argon_run(|| panic!("blocking job panicked")).await,
            Err(AppError::Problem {
                status: 500,
                code: "INTERNAL_ERROR",
                ..
            })
        ));

        let held = ARGON_SEM
            .acquire_many((ARGON_SEM.available_permits() - 1) as u32)
            .await
            .unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let request = tokio::spawn(argon_run(move || {
            started_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));
        tokio::time::timeout(Duration::from_secs(5), started_rx)
            .await
            .unwrap()
            .unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        let still_held = ARGON_SEM.try_acquire().is_err();
        release_tx.send(()).unwrap();
        let released = tokio::time::timeout(Duration::from_secs(5), ARGON_SEM.acquire())
            .await
            .unwrap()
            .unwrap();
        assert!(
            still_held,
            "cancelled request released a running job's permit"
        );
        drop((held, released));
    }
}

#[cfg(test)]
mod password_compat_tests {
    /// argon2 0.5 寫進資料庫的雜湊；升級套件後既有使用者仍要能登入。
    #[test]
    fn verifies_hash_written_by_argon2_0_5() {
        let old = "$argon2id$v=19$m=19456,t=2,p=1$XuiBcoOUE3LjlT7IrpUU2w$Dsf1Sty23AVYbq4j+JQV3cSpA1Mo7IhvuZtv7TKUGec";
        assert!(super::verify_pw("舊密碼-correct-horse", old));
        assert!(!super::verify_pw("wrong", old));
        // 新雜湊的演算法與成本參數不可因升級而悄悄改變
        assert!(super::hash_pw("x")
            .unwrap()
            .starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    }
}
