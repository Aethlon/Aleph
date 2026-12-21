//! Cheap connection warmup for a provider origin.
//!
//! The first request to a provider pays DNS, TCP and TLS before it can send a
//! byte. Warming the origin in the background moves that cost off the first
//! turn: the shared client's pool already holds an open connection when the
//! real request arrives.
//!
//! Warmup is deliberately credential-free: it sends a bare `HEAD /` to the
//! origin the chat request will use. Nothing secret goes on the wire, so a
//! warmup can never leak a key to a misconfigured endpoint, and it still warms
//! the exact pool entry (scheme + host + port) the turn will reuse.

use std::time::{Duration, Instant};

/// Short by design: warmup is a head start, not a request. It must never
/// occupy a connection or a task for long.
pub const WARM_TIMEOUT: Duration = Duration::from_secs(4);

/// What one warmup attempt achieved. Carries no headers, body or credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmReport {
    /// `scheme://host[:port]` - never userinfo, path, query or fragment.
    pub origin: String,
    /// HTTP status, if a response arrived. Any status counts as warm: a 401
    /// or 404 still completed the handshake and left a pooled connection.
    pub status: Option<u16>,
    pub elapsed_ms: u64,
}

/// Origin of `url`, with anything credential-bearing stripped.
///
/// This is the only value a warmup reports, so userinfo, path, query and
/// fragment (the places a key can hide) are dropped here rather than trusted
/// to every log site.
pub fn warm_origin_of(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    })
}

/// Open (or reuse) one connection to `url`'s origin on the shared client.
///
/// Resolves DNS, completes the TCP/TLS handshake and returns the connection to
/// the pool. Any HTTP status is a success for warmup purposes; only transport
/// failures are errors, and those are reported without the URL so a
/// credential embedded in it can never reach a log.
pub async fn warm_origin(
    url: &str,
    provider_id: &str,
    timeout: Duration,
) -> Result<WarmReport, String> {
    let started = Instant::now();
    let origin = warm_origin_of(url)
        .ok_or_else(|| "warmup: endpoint is not a valid http(s) URL".to_string())?;
    let client = super::shared_http_client_for(provider_id)
        .map_err(|_| "warmup: HTTP client unavailable".to_string())?;
    let response = tokio::time::timeout(timeout, client.head(format!("{origin}/")).send())
        .await
        .map_err(|_| format!("warmup: no response within {}ms", timeout.as_millis()))?
        .map_err(|e| format!("warmup: request failed: {}", e.without_url()))?;
    let status = response.status().as_u16();
    // Drain so the connection goes back to the pool instead of being dropped
    // with the response.
    let _ = response.bytes().await;
    Ok(WarmReport {
        origin,
        status: Some(status),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Minimal HTTP/1.1 keep-alive origin. Counts TCP accepts, so a test can
    /// prove two requests reused one connection, and answers every request on
    /// a connection until the peer closes it.
    async fn mock_origin(
        requests: usize,
    ) -> (String, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let counter = accepts.clone();
        let server = tokio::spawn(async move {
            let mut served = 0usize;
            while served < requests {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                loop {
                    let Ok(n) = socket.read(&mut buf).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    let _ = socket
                        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                        .await;
                    served += 1;
                    if served >= requests {
                        break;
                    }
                }
                if served >= requests {
                    break;
                }
            }
        });
        (
            format!("http://{addr}/v1/chat/completions"),
            accepts,
            server,
        )
    }

    #[test]
    fn origin_drops_every_credential_bearing_part() {
        assert_eq!(
            warm_origin_of("https://user:secret@api.example.com:8443/v1/chat?key=abc#frag"),
            Some("https://api.example.com:8443".to_string())
        );
        assert_eq!(
            warm_origin_of("http://localhost:11434/v1/chat/completions"),
            Some("http://localhost:11434".to_string())
        );
        assert_eq!(warm_origin_of("not a url"), None);
        assert_eq!(warm_origin_of("ftp://example.com/x"), None);
    }

    #[tokio::test]
    async fn warmup_reports_origin_status_and_time() {
        let (url, accepts, server) = mock_origin(1).await;
        let report = warm_origin(&url, "openai", Duration::from_secs(2))
            .await
            .expect("a local origin accepts a HEAD");
        assert_eq!(report.status, Some(200));
        assert!(report.origin.starts_with("http://127.0.0.1:"));
        assert!(report.elapsed_ms < 2_000);
        assert_eq!(accepts.load(Ordering::SeqCst), 1);
        server.abort();
    }

    /// The shared client keeps its pool: two warmups of one origin open a
    /// single TCP connection and reuse it for the second request.
    #[tokio::test]
    async fn a_second_warmup_reuses_the_pooled_connection() {
        let (url, accepts, server) = mock_origin(2).await;
        warm_origin(&url, "openai", Duration::from_secs(2))
            .await
            .unwrap();
        warm_origin(&url, "openai", Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(
            accepts.load(Ordering::SeqCst),
            1,
            "the second warmup must reuse the pooled connection, not dial again"
        );
        server.abort();
    }

    /// A provider that is down must produce a short, plain error - never a URL
    /// that could carry a key.
    #[tokio::test]
    async fn a_failed_warmup_is_a_plain_error_without_the_endpoint() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let err = warm_origin(
            &format!("http://user:sekret@127.0.0.1:{port}/v1"),
            "openai",
            Duration::from_millis(500),
        )
        .await
        .expect_err("nothing listens on the dropped port");
        assert!(!err.contains("sekret"), "credential leaked into {err}");
        assert!(!err.contains("user"), "userinfo leaked into {err}");
    }

    /// Before the shared client, every `Client::new` built two reqwest
    /// clients (TLS backend setup included). It now clones one shared pool.
    /// Printed numbers are for the latency report; run with `--nocapture`.
    #[test]
    fn shared_client_construction_is_nearly_free_after_the_first() {
        let cold = {
            let started = Instant::now();
            let _ = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .build()
                .unwrap();
            started.elapsed()
        };
        let _ = crate::llm::Client::new().unwrap();
        let started = Instant::now();
        for _ in 0..100 {
            let _ = crate::llm::Client::new().unwrap();
        }
        let per = started.elapsed() / 100;
        eprintln!("cold reqwest client build: {cold:?}; shared Client::new: {per:?}");
        assert!(per < Duration::from_millis(2));
    }
}
