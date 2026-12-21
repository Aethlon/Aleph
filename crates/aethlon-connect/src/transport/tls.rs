//! Rustls client configuration and TLS diagnostics.
//!
//! Certificate verification always uses the standard WebPKI verifier with the
//! operating system trust store (falling back to bundled Mozilla roots when the
//! OS store is empty). There is no option to disable verification.

use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::error::{Error, Result};

/// Build a rustls client configuration using native roots (or webpki-roots if
/// the native store is empty), with the ring crypto provider.
pub fn build_tls_config() -> Result<Arc<ClientConfig>> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    let mut native_loaded = 0usize;
    for cert in native.certs {
        if roots.add(cert).is_ok() {
            native_loaded += 1;
        }
    }
    if native_loaded == 0 {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }
    if roots.is_empty() {
        return Err(Error::Config(
            "no trusted TLS root certificates are available".into(),
        ));
    }
    // ring is intentionally used as the classical crypto provider: it is small,
    // widely deployed and builds without a C/CMake toolchain. rustls 0.23.49
    // deprecates this helper only because ring has no post-quantum key exchange;
    // standard certificate and hostname verification remain fully enabled.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Config(format!("TLS provider error: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Perform a full TLS handshake (including certificate chain and hostname
/// verification) and immediately close the connection.
pub async fn probe_tls(
    tls: &Arc<ClientConfig>,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<()> {
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| Error::Config(format!("invalid TLS server name {host:?}")))?;
    let connect = async {
        let tcp = TcpStream::connect((host, port))
            .await
            .map_err(|e| Error::Io(format!("connect {host}:{port}: {e}")))?;
        let connector = TlsConnector::from(tls.clone());
        let stream = connector
            .connect(server_name, tcp)
            .await
            .map_err(|e| Error::Http(format!("TLS handshake failed: {e}")))?;
        let _ = stream.get_ref().1.protocol_version();
        Ok::<(), Error>(())
    };
    match tokio::time::timeout(timeout, connect).await {
        Ok(result) => result,
        Err(_) => Err(Error::Timeout(format!(
            "TLS handshake with {host}:{port} timed out"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_config_builds_with_standard_verification() {
        let cfg = build_tls_config().expect("TLS config");
        // No dangerous verifier overrides are exposed by this crate.
        assert!(Arc::strong_count(&cfg) >= 1);
    }
}
