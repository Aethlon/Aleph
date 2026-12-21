//! The on-disk layout under `~/.haru/lsp/`, and the arithmetic that decides
//! what to throw away.
//!
//! ```text
//! ~/.haru/lsp/
//!   node/<version>/          managed Node runtime (node.exe, or bin/node)
//!   node/<version>.json      its verified digest + entry point
//!   <lang>/<version>/        extracted server package
//!   <lang>/<version>.json    its verified digest + entry point
//!   .tmp-*                   staged, unverified - swept on every resolve
//! ```
//!
//! One property of this store is load-bearing and is why [`eviction_plan`]
//! takes the in-use version as an explicit argument instead of reading a global:
//! **the in-use version is never evicted.** A long-running backend holds the
//! server's `node.exe` and its `.js` files open for the life of the process.
//! Deleting them on Windows fails outright; on Unix it succeeds and leaves a
//! running server whose files vanish mid-session.

use super::release::compare_versions;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How many versions of one thing are kept. The newest is always kept because
/// the next resolve wants it. The second slot is the fallback: when an upgrade
/// fails on a bad network, the previously downloaded version is what keeps the
/// language working. Eviction never touches the in-use version, so an old
/// running install is safe even when that pushes the count past the cap.
pub const KEEP_VERSIONS: usize = 2;

/// Prefix of staged, unverified files. Shared with the download module's sweep.
pub const TMP_PREFIX: &str = ".tmp-";

/// The manifest written beside every installed version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallRecord {
    pub version: String,
    /// Lowercase hex sha256 of the archive this tree was extracted from.
    pub sha256: String,
    /// Path of the executable (Node runtime) or the JS entry point (server
    /// package), relative to the version directory. Stored so a resolve never
    /// has to re-derive the layout from knowledge that lives in two places.
    pub entry: String,
    /// The original asset name, for diagnostics.
    pub asset: String,
    /// Epoch seconds. Not used for ordering - `compare_versions` is - but it is
    /// the only way to answer "how old is this install" without a history.
    #[serde(default)]
    pub installed_at: u64,
}

impl InstallRecord {
    /// Resolve the record to a file that actually exists, or `None`.
    ///
    /// A record whose entry has gone missing is not an install. Trusting it
    /// would hand back a path that does not exist, which fails much later and
    /// much more confusingly than this does now.
    pub fn resolves(&self, version_dir: &Path) -> Option<PathBuf> {
        let entry = version_dir.join(&self.entry);
        entry.is_file().then_some(entry)
    }
}

/// One installed version on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    pub dir: PathBuf,
    pub record: InstallRecord,
}

/// `~/.haru/lsp`. Falls back to a relative `.haru/lsp` when the home directory
/// cannot be determined, matching `install.rs` rather than failing a resolve.
pub fn lsp_root() -> PathBuf {
    #[cfg(not(test))]
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    #[cfg(test)]
    let home = test_home();
    PathBuf::from(home).join(".haru").join("lsp")
}

// Concurrent test binaries must not publish into or clean up each other's
// installs, or touch the user's managed servers.
#[cfg(test)]
fn test_home() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| std::env::temp_dir().join(format!("haru-lsp-{}", uuid::Uuid::new_v4())))
        .clone()
}

pub fn node_dir(version: &str) -> PathBuf {
    lsp_root().join("node").join(sanitize_version(version))
}

pub fn server_dir(lang: &str, version: &str) -> PathBuf {
    lsp_root()
        .join(sanitize_component(lang))
        .join(sanitize_version(version))
}

/// Turn an untrusted name (a release tag, a language id) into a path component
/// that cannot carry a separator. `1.1.414` and `python` pass through
/// unchanged; `../../etc` cannot.
pub fn sanitize_component(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    let trimmed = cleaned.trim_matches('.').to_string();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed
    }
}

pub fn sanitize_version(version: &str) -> String {
    sanitize_component(version.strip_prefix('v').unwrap_or(version))
}

/// Path of a version directory's manifest: `<version>.json`, as a sibling.
///
/// Built by *appending* rather than with `Path::with_extension`, which would
/// rewrite the last dot-separated component: `with_extension("json")` on
/// `1.1.414` yields `1.1.json`, so every version of a server would share one
/// manifest name and the newest install would silently claim the others.
fn record_path_for(dir: &Path) -> PathBuf {
    let mut name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".to_string());
    name.push_str(".json");
    dir.with_file_name(name)
}

/// Enumerate the installed versions of one server, newest first.
pub fn installed_server_versions(lang: &str) -> Vec<Installed> {
    list_versions_in(&lsp_root().join(sanitize_component(lang)))
}

/// Enumerate the installed Node runtimes, newest first.
pub fn installed_node_versions() -> Vec<Installed> {
    list_versions_in(&lsp_root().join("node"))
}

/// A directory is an install only if it has a readable manifest *and* is not a
/// staging directory. A directory without a manifest is either an interrupted
/// extraction or a foreign directory; neither may be executed.
fn list_versions_in(base: &Path) -> Vec<Installed> {
    let Ok(entries) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let mut out: Vec<Installed> = entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(TMP_PREFIX) {
                return None;
            }
            let dir = entry.path();
            let text = std::fs::read_to_string(record_path_for(&dir)).ok()?;
            let record: InstallRecord = serde_json::from_str(&text).ok()?;
            Some(Installed {
                version: record.version.clone(),
                dir,
                record,
            })
        })
        .collect();
    out.sort_by(|a, b| compare_versions(&b.version, &a.version));
    out
}

/// Which versions to delete, as a pure function of what is installed, what is
/// running, and how many are kept.
///
///  1. `in_use` is never in the output.
///  2. The newest `keep` are never in the output.
///  3. Everything else is evicted oldest-first, so an early failure leaves the
///     most versions rather than the fewest.
pub fn eviction_plan(
    installed_versions: &[String],
    in_use: Option<&str>,
    keep: usize,
) -> Vec<String> {
    let mut sorted = installed_versions.to_vec();
    sorted.sort_by(|a, b| compare_versions(b, a)); // newest first

    let mut protected: HashSet<String> = sorted.iter().take(keep.max(1)).cloned().collect();
    if let Some(v) = in_use {
        protected.insert(v.to_string());
    }

    let mut evict = Vec::new();
    for version in sorted.iter().rev() {
        if protected.contains(version) {
            continue;
        }
        evict.push(version.clone());
    }
    evict
}

lazy_static::lazy_static! {
    /// Serialises installs. Two resolves of the same server racing would both
    /// rename into the same version directory, and the eviction sweep would race
    /// the rename. A single mutex is free next to a download.
    static ref INSTALL_LOCK: Mutex<()> = Mutex::new(());
}

/// Run `f` with the install lock held.
pub fn with_install_lock<T>(f: impl FnOnce() -> T) -> T {
    let _guard = INSTALL_LOCK.lock();
    f()
}

/// Write the manifest beside a freshly extracted version directory. Written
/// *after* the atomic rename, so a crash mid-install leaves an unmanifested
/// directory that [`list_versions_in`] ignores.
pub fn write_record(dir: &Path, record: &InstallRecord) -> Result<(), String> {
    let path = record_path_for(dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    let bytes =
        serde_json::to_vec_pretty(record).map_err(|e| format!("encoding install record: {}", e))?;
    std::fs::write(&path, bytes).map_err(|e| format!("writing {}: {}", path.display(), e))
}

/// Delete the version directories [`eviction_plan`] selects, plus each one's
/// manifest. Returns the versions actually removed.
fn retire_from(installed: Vec<Installed>, in_use: Option<&str>) -> Vec<String> {
    let versions: Vec<String> = installed.iter().map(|i| i.version.clone()).collect();
    let plan = eviction_plan(&versions, in_use, KEEP_VERSIONS);
    let mut removed = Vec::new();
    for version in plan {
        let Some(entry) = installed.iter().find(|i| i.version == version) else {
            continue;
        };
        let _ = std::fs::remove_file(record_path_for(&entry.dir));
        if std::fs::remove_dir_all(&entry.dir).is_ok() {
            removed.push(version);
        }
    }
    removed
}

/// Retire superseded server versions. Never removes `in_use`.
pub fn retire_server_versions(lang: &str, in_use: Option<&str>) -> Vec<String> {
    retire_from(installed_server_versions(lang), in_use)
}

/// Retire superseded Node runtimes. Never removes `in_use`.
pub fn retire_node_versions(in_use: Option<&str>) -> Vec<String> {
    retire_from(installed_node_versions(), in_use)
}

/// Now, in epoch seconds. Best effort: a system clock behind 1970 is not a
/// reason to refuse an install.
pub fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
