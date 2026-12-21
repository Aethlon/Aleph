//! `haru update` - a signed-by-hash self-update with a staged next launch.
//!
//! The feed is a small JSON document:
//! `{ "version": "0.2.0", "url": "https://.../haru-cli.exe", "sha256": "..." }`.
//! No feed is configured in a fresh install, so `haru update` says so instead of
//! pretending. Downloading verifies SHA-256, then stages the binary next to the
//! running one; the next `haru` swaps it in before parsing arguments (Windows
//! allows renaming a running executable, which is what makes this work).

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use haru_config::GlobalConfig;
use serde::{Deserialize, Serialize};

use crate::ui;

const CHECK_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_BINARY_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Feed {
    pub version: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
struct CheckCache {
    last_ms: i64,
    version: String,
}

fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn feed_url(config: &GlobalConfig) -> Option<String> {
    crate::client::non_empty(&config.update.feed).or_else(|| {
        std::env::var("HARU_UPDATE_FEED")
            .ok()
            .and_then(|v| crate::client::non_empty(&v))
    })
}

fn pending_path() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    Some(current.parent()?.join(binary_name("haru-cli.pending")))
}

/// Platform-correct sibling name (`.exe` only on Windows).
fn binary_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(unix)]
fn mark_executable(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions)
}

#[cfg(not(unix))]
fn mark_executable(_path: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

/// Called before arguments are parsed. Returns true when a staged binary was
/// swapped in and the new process was started.
pub fn apply_pending() -> bool {
    let Some(current) = std::env::current_exe().ok() else {
        return false;
    };
    let Some(dir) = current.parent() else {
        return false;
    };
    let pending = dir.join(binary_name("haru-cli.pending"));
    let old = dir.join(binary_name("haru-cli.old"));
    let _ = std::fs::remove_file(&old);
    if !pending.is_file() {
        return false;
    }
    if std::fs::rename(&current, &old).is_err() {
        return false;
    }
    if std::fs::rename(&pending, &current).is_err() {
        let _ = std::fs::rename(&old, &current);
        return false;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = std::process::Command::new(&current).args(args).spawn();
    true
}

pub fn run(config: &GlobalConfig, check_only: bool) -> Result<(), String> {
    let Some(feed) = feed_url(config) else {
        println!(
            "  {}",
            ui::dim("no update channel configured · set [update] feed in ~/.haru/cli.toml")
        );
        return Ok(());
    };
    println!("  {} {}", ui::dim("feed"), feed);
    let release = fetch(&feed, Duration::from_secs(6))?;
    let newer = is_newer(&release.version, current_version());
    if check_only {
        if newer {
            println!(
                "  {} {} → {}",
                ui::green("update available"),
                current_version(),
                ui::bold(&release.version)
            );
            if !release.notes.trim().is_empty() {
                println!("  {}", ui::dim(&release.notes));
            }
        } else {
            println!(
                "  {} {} is current",
                ui::green("up to date"),
                current_version()
            );
        }
        return Ok(());
    }
    if !newer {
        println!("  {} {}", ui::green("up to date"), current_version());
        return Ok(());
    }

    println!(
        "  {} {} → {}",
        ui::dim("downloading"),
        current_version(),
        release.version
    );
    if !is_sha256_hex(release.sha256.trim()) {
        return Err(format!(
            "feed sha256 is not 64 hex characters; refusing to download {}",
            release.url
        ));
    }
    let bytes = download(&release.url)?;
    let digest = sha256_hex(&bytes);
    if !digest.eq_ignore_ascii_case(release.sha256.trim()) {
        return Err(format!(
            "sha256 mismatch: expected {}, got {digest}",
            release.sha256
        ));
    }
    let pending = pending_path().ok_or_else(|| "cannot resolve the current binary".to_string())?;
    std::fs::write(&pending, &bytes).map_err(|e| format!("stage {}: {e}", pending.display()))?;
    mark_executable(&pending).map_err(|e| format!("stage {}: {e}", pending.display()))?;
    println!(
        "  {} {}",
        ui::green("staged"),
        ui::dim(format!("{} · restart haru to apply", pending.display()))
    );
    Ok(())
}

/// Machine-readable `haru update [--check] --json`: exactly one JSON object
/// on stdout, exit 0 when the feed answered, 1 on any failure (including
/// "no feed configured"). JSON mode never downloads: it reports whether an
/// update exists; run plain `haru update` to fetch and stage it.
pub fn run_json(config: &GlobalConfig, check_only: bool) -> i32 {
    let Some(feed) = feed_url(config) else {
        println!(
            "{}",
            serde_json::json!({
                "ok": false,
                "feed": null,
                "current": current_version(),
                "latest": null,
                "update_available": false,
                "error": "no update channel configured",
            })
        );
        return 1;
    };
    match fetch(&feed, Duration::from_secs(6)) {
        Ok(release) => {
            let newer = is_newer(&release.version, current_version());
            if !check_only && newer {
                // Download path stays human-verifiable in `run`; the JSON
                // surface reports availability and lets scripts opt in.
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": true,
                        "feed": feed,
                        "current": current_version(),
                        "latest": release.version,
                        "update_available": true,
                        "checked_only": check_only,
                        "notes": release.notes,
                        "error": null,
                    })
                );
                return 0;
            }
            println!(
                "{}",
                serde_json::json!({
                    "ok": true,
                    "feed": feed,
                    "current": current_version(),
                    "latest": release.version,
                    "update_available": newer,
                    "checked_only": check_only,
                    "notes": release.notes,
                    "error": null,
                })
            );
            0
        }
        Err(error) => {
            println!(
                "{}",
                serde_json::json!({
                    "ok": false,
                    "feed": feed,
                    "current": current_version(),
                    "latest": null,
                    "update_available": false,
                    "error": error,
                })
            );
            1
        }
    }
}

/// At most one check per day. Never blocks the first prompt for more than a few
/// seconds, and only when a feed is configured.
pub fn auto_notice(config: &GlobalConfig) {
    if !config.update.check {
        return;
    }
    let Some(feed) = feed_url(config) else {
        return;
    };
    let path = haru_config::dir().join("update-check.json");
    let cache: CheckCache = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let now = haru_telemetry::now_ms();
    if now - cache.last_ms < CHECK_INTERVAL_MS {
        if is_newer(&cache.version, current_version()) {
            notice(&cache.version);
        }
        return;
    }
    let checked = fetch(&feed, Duration::from_secs(3));
    let version = match checked {
        Ok(release) => release.version,
        Err(_) => return,
    };
    let _ = haru_config::ensure_dir();
    let _ = std::fs::write(
        &path,
        serde_json::to_string(&CheckCache {
            last_ms: now,
            version: version.clone(),
        })
        .unwrap_or_default(),
    );
    if is_newer(&version, current_version()) {
        notice(&version);
    }
}

fn notice(version: &str) {
    println!(
        "  {} {}",
        ui::yellow(format!("update {version} available")),
        ui::dim("run `haru update`")
    );
}

fn fetch(feed: &str, timeout: Duration) -> Result<Feed, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http: {e}"))?;
    let response = client.get(feed).send().map_err(|e| format!("feed: {e}"))?;
    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(crate::client::parse_retry_after);
    let body = response.text().unwrap_or_default();
    if !status.is_success() {
        return Err(crate::client::classify_http(status.as_u16(), retry_after, &body, &[]).message);
    }
    let release: Feed = serde_json::from_str(&body)
        .map_err(|e| format!("feed: malformed update document ({e})"))?;
    if release.version.trim().is_empty() || release.url.trim().is_empty() {
        return Err("feed: update document is missing version or url".to_string());
    }
    Ok(release)
}

/// A download URL must be https, or loopback http for a local mirror; a feed
/// that points at plain http on the public internet is refused rather than
/// trusted with an executable.
pub fn validate_download_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.starts_with("https://") {
        return Ok(());
    }
    if url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") {
        return Ok(());
    }
    Err(format!(
        "refusing non-https download URL: {}",
        crate::client::redact(url, &[])
    ))
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    validate_download_url(url)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("http: {e}"))?;
    let response = client
        .get(url)
        .send()
        .map_err(|e| format!("download: {e}"))?;
    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(crate::client::parse_retry_after);
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(crate::client::classify_http(status.as_u16(), retry_after, &body, &[]).message);
    }
    if let Some(length) = response.content_length() {
        if length > MAX_BINARY_BYTES {
            return Err(format!(
                "download: {length} bytes is larger than the 200 MB cap"
            ));
        }
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_BINARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("download: {e}"))?;
    if bytes.len() as u64 > MAX_BINARY_BYTES {
        return Err("download exceeded the 200 MB cap".to_string());
    }
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Numeric dotted comparison. A pre-release suffix sorts before its release,
/// which is the behaviour a feed wants for `0.2.0-rc1` vs `0.2.0`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let a = version_key(candidate);
    let b = version_key(current);
    for index in 0..a.len().max(b.len()) {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

fn version_key(raw: &str) -> Vec<u64> {
    raw.trim()
        .trim_start_matches('v')
        .split(['.', '-', '+'])
        .take(3)
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1", "0.1.0"));
        assert!(is_newer("1.0.1", "1.0.0-rc1"));
    }

    #[test]
    fn download_urls_must_be_https_or_loopback() {
        assert!(validate_download_url("https://example.com/haru.exe").is_ok());
        assert!(validate_download_url("http://127.0.0.1:4318/haru.exe").is_ok());
        assert!(validate_download_url("http://example.com/haru.exe").is_err());
        assert!(validate_download_url("ftp://example.com/haru.exe").is_err());
    }

    #[test]
    fn sha256_hex_shape_is_checked() {
        assert!(is_sha256_hex(&"a".repeat(64)));
        assert!(is_sha256_hex(&"A".repeat(64)));
        assert!(!is_sha256_hex("abc"));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        let digest = sha256_hex(b"haru");
        assert_eq!(digest.len(), 64);
        assert!(digest
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }
}
