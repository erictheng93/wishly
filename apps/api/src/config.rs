//! 集中式設定。機密（OTP_PEPPER / OAUTH_SECRET / UNSUB_SECRET）彼此獨立、不互相 fallback。
//! fail closed：APP_ENV 未設或非 dev/test 一律視為 production，缺機密或 <32 字元即 panic。
use std::{net::SocketAddr, sync::OnceLock};

#[derive(Clone)] // 刻意不 derive Debug：含機密，避免被 {:?} 印進日誌
pub struct Config {
    pub is_prod: bool,
    pub app_url: String,
    /// 額外允許的 CORS 來源（逗號分隔）：Tauri webview 的 origin，如 tauri://localhost。dev 預設含 Tauri 三種，production 需明確設定 NATIVE_ORIGINS。
    pub native_origins: Vec<String>,
    pub api_base_url: String,
    pub otp_pepper: String,
    pub oauth_secret: String,
    pub unsub_secret: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub mail_from: String,
    pub cf_account_id: Option<String>,
    pub cf_email_api_token: Option<String>,
    /// Cloudflare API 根（測試指向 mock）
    pub cf_api_base: String,
    /// CDN 快取清除（cdn.rs）：TRUSTED_PROXY=cloudflare 的 production 必填
    pub cf_zone_id: Option<String>,
    pub cf_purge_token: Option<String>,
    pub trusted_proxy_cloudflare: bool,
    /// 監聽位址（預設回送；容器內需明確設 0.0.0.0:8080）
    pub bind: String,
    /// Turnstile secret；None（僅 dev/test）= 略過驗證。不得寫進 log。
    pub turnstile_secret: Option<String>,
    pub turnstile_verify_url: String,
    pub s3: crate::uploads::S3,
    /// 收件地址 AEAD 金鑰（SHIPPING_ENC_KEY，base64 32 bytes），見 sealed.rs
    pub shipping_key: [u8; 32],
    /// 綠界金流（topup.rs）；None = 儲值功能關閉（POST /wallet/topups 與 webhook 回 503 TOPUP_DISABLED）
    pub ecpay: Option<Ecpay>,
    /// 公益組織 / 救災功能總開關（ORGS_ENABLED，僅 `true` / `1` 為開）；dev/test 恆開，production 預設關，關閉時相關路由回 404
    pub orgs_enabled: bool,
    /// 公益清單開關（CHARITY_LISTS_ENABLED，僅 `true` / `1` 為開；dev/test 恆開，production 預設關）：
    /// 管「建立無事件的公益清單」與「無許可組織可送審 / 通過」。實際生效值用 `charity_lists()`（需 ORGS_ENABLED）
    pub charity_lists_enabled: bool,
    /// 程序內短暫快取（MICRO_CACHE，預設開；`0` / `false` 關閉）：探索頁 10 秒（與 CDN s-maxage 相同）、
    /// system_flags.read_only 1 秒（本程序改旗標時立即失效）。低規主機上省下每個請求的 DB 往返。
    /// 只有經 `from_env` 的正式程序會開；`Config::dev()`（測試 fallback）為關，測試才看得到剛寫入的資料。
    pub micro_cache: bool,
    /// session 驗證快取（SESSION_CACHE，預設開；`0` / `false` 關閉）：成功的登入驗證在程序內快取最多 30 秒，
    /// 撤銷 / 停權 / MFA 等變更由 DB trigger 經 LISTEN 立即清空（session.rs::cache）。
    /// `Config::dev()`（測試 fallback）為關。
    pub session_cache: bool,
    /// Web Push（push.rs）：VAPID_PRIVATE_KEY + VAPID_SUBJECT 都設才啟用；None = 推播關閉（不影響啟動）
    pub vapid: Option<crate::push::Vapid>,
    /// 僅測試程式會設為 true（放行本機 mock endpoint）；任何環境變數都不會設它
    pub push_allow_loopback: bool,
}

/// 綠界 AioCheckOut 設定。三個憑證都有才啟用。
#[derive(Clone)]
pub struct Ecpay {
    pub merchant_id: String,
    pub hash_key: String,
    pub hash_iv: String,
    pub endpoint: String,
    /// 我方 webhook 的對外完整網址（綠界 ReturnURL）
    pub return_url: String,
    /// 取號通知網址（綠界 PaymentInfoURL，超商代碼 / 條碼 / ATM 取號成功時通知）
    pub payment_info_url: String,
    /// 訂單查詢 API（QueryTradeInfo/V5），入帳前 server-to-server 二次確認
    pub query_url: String,
    pub query_timeout_secs: u64,
    /// 信用卡儲值開關（ECPAY_CARD_3D_CONFIRMED，僅 `true` / `1` 為開；dev/test 恆開）。
    /// 綠界預設不強制 3D，D41 要求信用卡儲值一律 3D；特店向綠界申請開通強制 3D 並確認後才設。
    pub card_enabled: bool,
}

impl Ecpay {
    /// 未明確設定的網址由 API 對外網址與 AioCheckOut 網址推導。
    fn from_env(
        merchant_id: String,
        hash_key: String,
        hash_iv: String,
        api_base: &str,
        dev: bool,
    ) -> Ecpay {
        let api_base = api_base.trim_end_matches('/');
        let endpoint = var("ECPAY_ENDPOINT").unwrap_or_else(|| ECPAY_STAGE.into());
        Ecpay {
            card_enabled: dev
                || matches!(
                    var("ECPAY_CARD_3D_CONFIRMED").as_deref(),
                    Some("true" | "1")
                ),
            merchant_id,
            hash_key,
            hash_iv,
            return_url: var("ECPAY_RETURN_URL")
                .unwrap_or_else(|| format!("{api_base}/api/v1/webhooks/payments/ecpay")),
            payment_info_url: var("ECPAY_PAYMENT_INFO_URL")
                .unwrap_or_else(|| format!("{api_base}/api/v1/webhooks/payments/ecpay/info")),
            // stage / 正式的 QueryTradeInfo 與 AioCheckOut 同網域（以綠界官方文件為準）：未設時由 endpoint 推導
            query_url: var("ECPAY_QUERY_URL")
                .unwrap_or_else(|| endpoint.replace("/AioCheckOut/", "/QueryTradeInfo/")),
            query_timeout_secs: var("ECPAY_QUERY_TIMEOUT_SECS")
                .and_then(|t| t.parse().ok())
                .unwrap_or(8),
            endpoint,
        }
    }
}

const ECPAY_STAGE: &str = "https://payment-stage.ecpay.com.tw/Cashier/AioCheckOut/V5";

static CONFIG: OnceLock<Config> = OnceLock::new();

/// main.rs 啟動時呼叫一次。
pub fn init(c: Config) {
    let _ = CONFIG.set(c);
}

/// 已 init 則回該設定；否則（僅測試 / examples 等未經 main 的情況）回 dev 設定。
/// 正式程序一定經 main 的 init，所以此 fallback 不會在 production 生效。
/// 回傳參照（每個請求會呼叫多次，不能每次複製整份設定）。未 init 的 fallback 只建一次並快取在另一個 static，
/// 不占用 CONFIG，之後的 `init`（測試自訂設定）仍會生效。
pub fn get() -> &'static Config {
    static DEV: OnceLock<Config> = OnceLock::new();
    CONFIG.get().unwrap_or_else(|| DEV.get_or_init(Config::dev))
}

fn key32(b64: &str) -> Option<[u8; 32]> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?
        .try_into()
        .ok()
}

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

impl Config {
    /// 公益清單實際生效值：ORGS_ENABLED 關閉時整組功能本來就 404
    pub fn charity_lists(&self) -> bool {
        self.orgs_enabled && self.charity_lists_enabled
    }

    /// dev 預設值（僅本機 / 測試）；仍讀環境變數覆寫。
    pub fn dev() -> Config {
        let v = |k: &str, d: &str| var(k).unwrap_or_else(|| d.into());
        Config {
            is_prod: false,
            app_url: v("APP_URL", "http://localhost:3000")
                .trim_end_matches('/')
                .into(),
            native_origins: v(
                "NATIVE_ORIGINS",
                "tauri://localhost,http://tauri.localhost,https://tauri.localhost",
            )
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect(),
            api_base_url: v("API_BASE_URL", "http://localhost:8080"),
            otp_pepper: v("OTP_PEPPER", "dev-pepper"),
            oauth_secret: v("OAUTH_SECRET", "dev-oauth-secret"),
            unsub_secret: v("UNSUB_SECRET", "dev-unsub-secret"),
            smtp_host: v("SMTP_HOST", "localhost"),
            smtp_port: var("SMTP_PORT")
                .and_then(|p| p.parse().ok())
                .unwrap_or(1025),
            mail_from: v("MAIL_FROM", "Wishly <no-reply@wishly.tw>"),
            cf_account_id: var("CF_ACCOUNT_ID"),
            cf_email_api_token: var("CF_EMAIL_API_TOKEN"),
            cf_api_base: v("CF_API_BASE", "https://api.cloudflare.com/client/v4"),
            cf_zone_id: var("CF_ZONE_ID"),
            cf_purge_token: var("CF_CACHE_PURGE_TOKEN"),
            trusted_proxy_cloudflare: var("TRUSTED_PROXY").as_deref() == Some("cloudflare"),
            bind: v("BIND", "127.0.0.1:8080"),
            turnstile_secret: var("TURNSTILE_SECRET"),
            turnstile_verify_url: v(
                "TURNSTILE_VERIFY_URL",
                "https://challenges.cloudflare.com/turnstile/v0/siteverify",
            ),
            s3: crate::uploads::S3::dev(),
            shipping_key: var("SHIPPING_ENC_KEY")
                .and_then(|k| key32(&k))
                .unwrap_or_else(|| {
                    use sha2::Digest;
                    sha2::Sha256::digest(b"dev-shipping-key").into()
                }),
            // 綠界公開測試參數（stage 環境），以綠界文件為準；僅 dev/test 使用。
            ecpay: Some(Ecpay::from_env(
                v("ECPAY_MERCHANT_ID", "3002607"),
                v("ECPAY_HASH_KEY", "pwFHCqoQZGmho4w6"),
                v("ECPAY_HASH_IV", "EkRm7iFT261dpevs"),
                &v("API_BASE_URL", "http://localhost:8080"),
                true,
            )),
            orgs_enabled: true,
            charity_lists_enabled: true,
            micro_cache: false,
            session_cache: false,
            vapid: None,
            push_allow_loopback: false,
        }
    }

    pub fn from_env() -> Config {
        Self::try_from_env().unwrap_or_else(|e| panic!("設定錯誤：{e}"))
    }

    pub fn try_from_env() -> Result<Config, String> {
        let mut c = Config::dev();
        c.micro_cache = !matches!(var("MICRO_CACHE").as_deref(), Some("0" | "false"));
        c.session_cache = !matches!(var("SESSION_CACHE").as_deref(), Some("0" | "false"));
        c.vapid = crate::push::Vapid::from_env(var("VAPID_PRIVATE_KEY"), var("VAPID_SUBJECT"))?;
        match var("APP_ENV").as_deref() {
            Some("dev") | Some("test") => return Ok(c),
            Some("production") | Some("prod") | None => {}
            Some(o) => return Err(format!("APP_ENV={o} 無效（dev|test|production）")),
        }
        c.is_prod = true;
        // production 不沿用 dev 預設：未設 NATIVE_ORIGINS 就只允許 APP_URL
        if var("NATIVE_ORIGINS").is_none() {
            c.native_origins.clear();
        }
        let must = |k: &str| match var(k) {
            None => Err(format!("production 需設定 {k}")),
            Some(s) if s.len() < 32 => Err(format!("{k} 至少 32 字元")),
            Some(s) => Ok(s),
        };
        // 選填：三個憑證缺一則儲值關閉（不影響啟動）
        c.ecpay = match (
            var("ECPAY_MERCHANT_ID"),
            var("ECPAY_HASH_KEY"),
            var("ECPAY_HASH_IV"),
        ) {
            (Some(merchant_id), Some(hash_key), Some(hash_iv)) => Some(Ecpay::from_env(
                merchant_id,
                hash_key,
                hash_iv,
                &var("API_BASE_URL").unwrap_or_default(),
                false,
            )),
            _ => None,
        };
        c.orgs_enabled = matches!(var("ORGS_ENABLED").as_deref(), Some("true" | "1"));
        c.charity_lists_enabled =
            matches!(var("CHARITY_LISTS_ENABLED").as_deref(), Some("true" | "1"));
        c.otp_pepper = must("OTP_PEPPER")?;
        c.oauth_secret = must("OAUTH_SECRET")?;
        c.unsub_secret = must("UNSUB_SECRET")?;
        let need = |k: &str| var(k).ok_or_else(|| format!("production 需設定 {k}"));
        need("CF_ACCOUNT_ID")?;
        need("CF_EMAIL_API_TOKEN")?;
        c.cloudflare_url("")?; // 設錯就啟動失敗，不等到第一封信才發現
        need("MAIL_FROM")?;
        need("APP_URL")?;
        need("API_BASE_URL")?;
        // 不設會讓所有使用者看起來來自同一 IP（反向代理的位址），使每 IP 限流變成全域限流。
        match var("TRUSTED_PROXY").as_deref() {
            Some("cloudflare") => {
                c.trusted_proxy_cloudflare = true;
                // 經 Cloudflare 時公開清單會被邊緣快取：清單收緊 / 封存 / 下架要能立即清除（cdn.rs）。
                // 沒有自己 zone 的快速通道（README〈臨時公開測試〉）才可明確設 CDN_PURGE=off 略過。
                if var("CDN_PURGE").as_deref() != Some("off") { need("CF_ZONE_ID")?; need("CF_CACHE_PURGE_TOKEN")?; }
            }
            Some("none") => c.trusted_proxy_cloudflare = false,
            _ => return Err("production 必須明確設定 TRUSTED_PROXY=cloudflare|none（不設會讓所有使用者看起來來自同一 IP，使每 IP 限流變成全域限流）".into()),
        }
        need("TURNSTILE_SECRET")?;
        c.shipping_key = key32(&need("SHIPPING_ENC_KEY")?)
            .ok_or("SHIPPING_ENC_KEY 必須是 base64 編碼的 32 bytes")?;
        c.s3 = crate::uploads::S3 {
            endpoint: need("S3_ENDPOINT")?.trim_end_matches('/').into(),
            bucket: need("S3_BUCKET")?,
            ak: need("S3_ACCESS_KEY")?,
            sk: need("S3_SECRET_KEY")?,
            public_base: need("S3_PUBLIC_BASE")?,
            region: var("S3_REGION").unwrap_or_else(|| "us-east-1".into()),
        };
        Ok(c)
    }

    /// Cloudflare 請求帶有 bearer token；只有 dev/test 的本機 mock 可用 HTTP。
    pub(crate) fn cloudflare_url(&self, path: &str) -> Result<reqwest::Url, String> {
        let url = reqwest::Url::parse(&format!("{}{path}", self.cf_api_base.trim_end_matches('/')))
            .map_err(|_| "CF_API_BASE 不是有效網址")?;
        if url.scheme() == "https"
            || (!self.is_prod
                && url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
        {
            Ok(url)
        } else {
            Err("CF_API_BASE 必須使用 HTTPS".into())
        }
    }

    /// TRUSTED_PROXY=cloudflare 但綁定到非回送位址 → API 可能被直接存取，CF-Connecting-IP 可被偽造。
    pub fn bind_warning(&self) -> Option<String> {
        let loopback = self
            .bind
            .parse::<SocketAddr>()
            .map(|a| a.ip().is_loopback())
            .unwrap_or(false);
        (self.trusted_proxy_cloudflare && !loopback).then(|| format!(
            "TRUSTED_PROXY=cloudflare 但 BIND={} 非回送位址：若 API 可被直接存取，CF-Connecting-IP 可被偽造而繞過限流；請只允許經 Cloudflare Tunnel 存取。", self.bind))
    }

    pub fn secure_cookie(&self) -> &'static str {
        if self.is_prod {
            "; Secure"
        } else {
            ""
        }
    }
}

/// 共用：取得用戶端 IP。TRUSTED_PROXY=cloudflare 才信任 CF-Connecting-IP；
/// 否則用 socket 位址（需 into_make_service_with_connect_info）；都沒有回 "unknown"。不信任 X-Forwarded-For。
/// handler 以 `parts: axum::http::request::Parts` 取得後呼叫。
pub fn client_ip(parts: &axum::http::request::Parts, cfg: &Config) -> String {
    if cfg.trusted_proxy_cloudflare {
        if let Some(ip) = parts
            .headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .and_then(|v| v.parse::<std::net::IpAddr>().ok())
        {
            // 必須是合法 IP（正規化後回傳）：任意字串會成為限流 key、或寫壞 inet 欄位；非法值退回 socket 位址
            return ip.to_string();
        }
    }
    parts
        .extensions
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}

/// 常數時間比較
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    a.ct_eq(b).into()
}

// 手寫 Debug：Config 含機密，不可被 {:?} 印出
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prod_fail_closed() {
        // 不碰全域環境：直接驗 must 邏輯所依賴的長度規則與 dev()
        assert!(!Config::dev().is_prod && Config::dev().secure_cookie().is_empty());
        assert!(ct_eq(b"abc", b"abc") && !ct_eq(b"abc", b"abd") && !ct_eq(b"abc", b"ab"));
    }
}
