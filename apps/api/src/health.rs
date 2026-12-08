//! 部署探針（掛在根路徑，不屬 /api/v1 公開契約）。
//! /healthz：liveness，不碰 DB，避免 DB 短暫故障讓編排層（Dokploy／Docker）不斷重啟服務。
//! /readyz：readiness／外部監控，`SELECT 1` 加 2 秒逾時；失敗只回固定訊息，不洩漏錯誤內容。
//! `probe`：映像 HEALTHCHECK（`wishly-api healthcheck`）用的同步 /healthz 探針，distroless 映像沒有 curl。
use crate::AppState;
use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
}

async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

async fn readyz(State(st): State<AppState>) -> (StatusCode, Json<Value>) {
    let probe = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&st.pool);
    match tokio::time::timeout(Duration::from_secs(2), probe).await {
        Ok(Ok(_)) => (StatusCode::OK, Json(json!({ "status": "ok" }))),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "readyz: db query failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "status": "unavailable" })),
            )
        }
        Err(_) => {
            tracing::warn!("readyz: db query timed out");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "status": "unavailable" })),
            )
        }
    }
}

/// 對 `addr` 發 GET /healthz，只有狀態列為 200 才回 true；連線與讀寫各 2 秒逾時。
pub fn probe(addr: &str) -> bool {
    let t = Duration::from_secs(2);
    let Some(sa) = addr.to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return false;
    };
    let Ok(mut s) = TcpStream::connect_timeout(&sa, t) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(t));
    let _ = s.set_write_timeout(Some(t));
    let req = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    let mut buf = [0u8; 12];
    s.write_all(req).is_ok() && s.read_exact(&mut buf).is_ok() && &buf == b"HTTP/1.1 200"
}

#[cfg(test)]
mod tests {
    use super::probe;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve(resp: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let _ = c.read(&mut [0u8; 256]);
            let _ = c.write_all(resp.as_bytes());
        });
        addr
    }

    #[test]
    fn probe_true_only_on_200() {
        assert!(probe(&serve(
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
        )));
        assert!(!probe(&serve("HTTP/1.1 503 Service Unavailable\r\n\r\n")));
    }

    #[test]
    fn probe_false_when_nothing_listens() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        drop(l);
        assert!(!probe(&addr));
    }
}
