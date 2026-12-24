//! RFC 9457 problem+json（錯誤碼總表見 docs/04 第 8 章）
use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;

#[derive(Debug)]
pub enum AppError {
    NotFound,
    WishlistRemoved,
    Unauthorized,
    Db(sqlx::Error),
    /// 通用 problem（切片 3）：任意 status/code，可附 errors[] 與 Retry-After
    /// 切片 1+2：problem + 額外頂層欄位（remaining / claim_id）
    Extra {
        status: u16,
        code: &'static str,
        detail: String,
        extra: serde_json::Value,
    },
    Problem {
        status: u16,
        code: &'static str,
        detail: String,
        errors: Option<serde_json::Value>,
        retry_after: Option<u64>,
    },
}

impl AppError {
    pub fn problem(status: u16, code: &'static str, detail: impl Into<String>) -> Self {
        AppError::Problem {
            status,
            code,
            detail: detail.into(),
            errors: None,
            retry_after: None,
        }
    }
    /// 422 VALIDATION_FAILED，單一欄位錯誤
    pub fn invalid(pointer: &str, code: &str, detail: &str) -> Self {
        AppError::Problem {
            status: 422,
            code: "VALIDATION_FAILED",
            detail: detail.into(),
            errors: Some(json!([{ "pointer": pointer, "code": code, "detail": detail }])),
            retry_after: None,
        }
    }
}

/// 手動解析的 JSON 請求本文上限（這些端點的合法本文都遠小於此）
pub const MAX_JSON_BODY: usize = 64 * 1024;

/// 先擋超長本文（413）再解析；格式錯誤沿用各處自己的 `bad` 錯誤
pub fn json_body<T: serde::de::DeserializeOwned>(
    b: &[u8],
    bad: impl FnOnce() -> AppError,
) -> Result<T, AppError> {
    if b.len() > MAX_JSON_BODY {
        return Err(AppError::problem(413, "PAYLOAD_TOO_LARGE", "請求內容過大"));
    }
    serde_json::from_slice(b).map_err(|_| bad())
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        AppError::Db(e)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::Extra {
            status,
            code,
            detail,
            extra,
        } = self
        {
            let mut body = json!({
                "type": format!("https://wishly.tw/problems/{}", code.to_lowercase().replace('_', "-")),
                "title": code, "status": status, "code": code, "detail": detail,
            });
            if let (Some(b), Some(x)) = (body.as_object_mut(), extra.as_object()) {
                b.extend(x.clone());
            }
            let st = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            return (
                st,
                [(header::CONTENT_TYPE, "application/problem+json")],
                Json(body),
            )
                .into_response();
        }
        if let AppError::Problem {
            status,
            code,
            detail,
            errors,
            retry_after,
        } = self
        {
            let st = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut body = json!({
                "type": format!("https://wishly.tw/problems/{}", code.to_lowercase().replace('_', "-")),
                "title": code, "status": status, "code": code, "detail": detail,
            });
            if let Some(e) = errors {
                body["errors"] = e;
            }
            let mut res = (
                st,
                [(header::CONTENT_TYPE, "application/problem+json")],
                Json(body),
            )
                .into_response();
            if let Some(r) = retry_after {
                res.headers_mut().insert(header::RETRY_AFTER, r.into());
            }
            return res;
        }
        let (status, code, title) = match &self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "NOT_FOUND", "找不到資源"),
            AppError::WishlistRemoved => (StatusCode::GONE, "WISHLIST_REMOVED", "此清單已被下架"),
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "請先登入"),
            AppError::Problem { .. } | AppError::Extra { .. } => unreachable!(),
            AppError::Db(e) if is_overload(e) => {
                // 6.4：連線池取不到 / 鎖等待或語句逾時 → 503 + Retry-After，不排隊堆積
                tracing::warn!(error = %e, "database overloaded");
                let mut res = (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [(header::CONTENT_TYPE, "application/problem+json")],
                    Json(json!({
                        "type": "https://wishly.tw/problems/service-unavailable",
                        "title": "系統忙碌中，請稍後再試", "status": 503, "code": "SERVICE_UNAVAILABLE",
                    })),
                )
                    .into_response();
                res.headers_mut().insert(header::RETRY_AFTER, 2.into());
                return res;
            }
            AppError::Db(e) => {
                tracing::error!(error = %e, "database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "系統錯誤",
                )
            }
        };
        let body = json!({
            "type": format!("https://wishly.tw/problems/{}", code.to_lowercase().replace('_', "-")),
            "title": title,
            "status": status.as_u16(),
            "code": code,
        });
        (
            status,
            [(header::CONTENT_TYPE, "application/problem+json")],
            Json(body),
        )
            .into_response()
    }
}

/// 暫時性、重試即可的資料庫錯誤：連線池逾時、lock_timeout（55P03）、statement_timeout（57014）、
/// 死結受害者（40P01）、序列化失敗（40001）
fn is_overload(e: &sqlx::Error) -> bool {
    match e {
        sqlx::Error::PoolTimedOut => true,
        sqlx::Error::Database(d) => matches!(
            d.code().as_deref(),
            Some("55P03" | "57014" | "40P01" | "40001")
        ),
        _ => false,
    }
}
