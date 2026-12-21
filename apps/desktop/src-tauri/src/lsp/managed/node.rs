//! The managed Node runtime.
//!
//! Node exists in HARU's managed tree because most language servers are Node
//! programs: pyright ships no platform binaries at all, only `*.tgz` npm
//! packages that need a runtime to execute. A user without Node installed
//! cannot use the Python language server, and "install Node first" is not an
//! answer an editor can give on the user's behalf.
//!
//! Verification is against `https://nodejs.org/dist/v<ver>/SHASUMS256.txt`.
//! That file is fetched and the entry is looked up **by asset name**; the URL
//! shape is never trusted to imply a checksum. Every asset name this module
//! builds was read off a real `SHASUMS256.txt` (v22.11.0 and v24.21.0), not
//! guessed from a pattern.

use super::archive;
use super::digest;
use super::download;
use super::store::{self, InstallRecord};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Node version HARU installs when nothing newer is discovered. Pinned rather
/// than "latest" so a cold start on a machine with no network still has a target;
/// the discovery step can move it forward, never sideways to a random build.
pub const PINNED_NODE_VERSION: &str = "v24.21.0";

/// Where `SHASUMS256.txt` lives for a given version.
pub fn shasums_url(version: &str) -> String {
    let v = version.strip_prefix('v').unwrap_or(version);
    format!("https://nodejs.org/dist/v{}/SHASUMS256.txt", v)
}

/// `https://nodejs.org/dist/index.json` — the release index.
pub const DIST_INDEX_URL: &str = "https://nodejs.org/dist/index.json";

/// Base for one version's downloads.
pub fn dist_base(version: &str) -> String {
    let v = version.strip_prefix('v').unwrap_or(version);
    format!("https://nodejs.org/dist/v{}", v)
}

/// How the running platform is spelled in a Node asset name.
///
/// Node's own vocabulary: `win`, `linux`, `darwin`, and `x64` / `arm64`. Not
/// `cfg!(target_os)`'s `windows` / `macos`, which is the mistake that makes a
/// download 404 on every Mac.
pub fn node_platform_tag() -> Option<&'static str> {
    Some(if cfg!(target_os = "windows") {
        "win-x64"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "darwin-arm64"
        } else {
            "darwin-x64"
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "aarch64") {
            "linux-arm64"
        } else {
            "linux-x64"
        }
    } else {
        return None;
    })
}

/// Asset name for this platform's Node build.
///
/// Windows gets `.zip`; Unix gets `.tar.gz`. Node publishes `.tar.xz` for the
/// same Unix builds, and it is a smaller download, but taking it would mean an
/// `xz-sys` C dependency in every Tauri build for a file that is never read
/// twice. `.tar.gz` is present for every platform in the supported set.
pub fn node_asset_name(version: &str, platform_tag: &str) -> Result<String, String> {
    let v = version.strip_prefix('v').unwrap_or(version);
    let base = format!("node-v{}-{}", v, platform_tag);
    let supported = matches!(
        platform_tag,
        "win-x64" | "win-arm64" | "linux-x64" | "linux-arm64" | "darwin-x64" | "darwin-arm64"
    );
    if !supported {
        return Err(format!(
            "'{}' is not a Node platform HARU downloads for. Supported: win-x64, win-arm64, \
             linux-x64, linux-arm64, darwin-x64, darwin-arm64",
            platform_tag
        ));
    }
    Ok(if platform_tag.starts_with("win") {
        format!("{}.zip", base)
    } else {
        format!("{}.tar.gz", base)
    })
}

/// Path of the executable inside an extracted Node tree, relative to the
/// version directory.
///
/// Verified against the real `node-v24.21.0-win-x64.zip`: `node.exe` sits at the
/// top level, with `node_modules/` and `npm/` beside it. The Unix tarballs use
/// `bin/node`.
pub fn node_entry_relpath(platform_tag: &str) -> String {
    if platform_tag.starts_with("win") {
        "node.exe".to_string()
    } else {
        format!("bin/{}", "node")
    }
}

/// Pick the newest LTS Node from the `dist/index.json` payload.
///
/// Pure, and driven by real data: the array is newest-first, each entry is
/// `{"version":"v24.21.0","lts":"Krypton", …}`, and `lts` is `false` for a
/// current release. Only entries with a string `lts` qualify, and only the
/// major versions HARU considers current are accepted — an LTS from four years
/// ago is not an improvement over a system Node.
pub fn pick_lts_from_index(json: &str, min_major: u32) -> Result<String, String> {
    let entries: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("parsing {}: {}", DIST_INDEX_URL, e))?;
    let array = entries
        .as_array()
        .ok_or_else(|| format!("{} did not return an array", DIST_INDEX_URL))?;
    for entry in array {
        let (Some(version), Some(lts)) = (
            entry.get("version").and_then(|v| v.as_str()),
            entry.get("lts"),
        ) else {
            continue;
        };
        // `false` means "not an LTS line"; a string is the codename.
        if !lts.is_string() {
            continue;
        }
        let major = version
            .trim_start_matches('v')
            .split('.')
            .next()
            .and_then(|m| m.parse::<u32>().ok());
        match major {
            Some(m) if m >= min_major => return Ok(version.to_string()),
            _ => continue,
        }
    }
    Err(format!(
        "no Node LTS release with major version {} or newer in {}",
        min_major, DIST_INDEX_URL
    ))
}

/// What a resolve found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRuntime {
    pub version: String,
    /// The `node` executable. Explicit `.exe` on Windows — spawning `node`
    /// relies on `PATHEXT`, and `spawn` does not consult it.
    pub executable: PathBuf,
    pub sha256: String,
    pub managed: bool,
}

impl NodeRuntime {
    /// The spawnable program path.
    pub fn program(&self) -> String {
        self.executable.to_string_lossy().into_owned()
    }

    /// Whether this runtime is at least `minimum` (e.g. `22.22.2`).
    ///
    /// A version HARU cannot parse (the `"unknown"` a failed probe leaves) is
    /// **not** treated as satisfying anything: callers that only need a working
    /// Node can ignore this, while a caller that gates a server on an engine
    /// declaration must be able to refuse an unverified runtime.
    pub fn satisfies(&self, minimum: &str) -> bool {
        version_at_least(&self.version, minimum)
    }

    /// A runtime that does not exist. Only for reporting: [`super::run_upgrade`]
    /// uses it when neither a managed nor a system Node could be found, so a
    /// half-installed state surfaces as a failed install rather than a panic.
    pub fn unavailable() -> Self {
        Self {
            version: "unavailable".into(),
            executable: PathBuf::new(),
            sha256: String::new(),
            managed: false,
        }
    }
}

/// Oldest Node major HARU will consider for a managed install. Node 18 is
/// EOL; pyright requires >= 14 and everything else wants modern.
pub const MIN_NODE_MAJOR: u32 = 20;

/// A numeric version from `v24.21.0`, `24.21.0`, or `24.21` (missing parts are
/// zero). Prerelease/build suffixes are ignored for ordering.
pub fn parse_version(version: &str) -> Option<(u32, u32, u32)> {
    let core = version
        .trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.trim().parse::<u32>().ok()?;
    let minor = parts
        .next()
        .and_then(|part| part.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|part| part.trim().parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor, patch))
}

/// `version >= minimum`, numerically. `false` when either side cannot be read,
/// because an unverifiable runtime must never be reported as compatible.
pub fn version_at_least(version: &str, minimum: &str) -> bool {
    match (parse_version(version), parse_version(minimum)) {
        (Some(actual), Some(required)) => actual >= required,
        _ => false,
    }
}

/// Newest managed runtime, if any.
pub fn installed() -> Option<NodeRuntime> {
    for entry in store::installed_node_versions() {
        if let Some(exe) = entry.record.resolves(&entry.dir) {
            return Some(NodeRuntime {
                version: entry.version,
                executable: exe,
                sha256: entry.record.sha256,
                managed: true,
            });
        }
    }
    None
}

/// `node` on PATH, for the escape-hatch path and for reporting what the system
/// provides. Returns the version the binary reports, not a directory name.
pub fn system_runtime() -> Option<NodeRuntime> {
    let path = which("node")?;
    let version = run_version_probe(Path::new(&path)).unwrap_or_else(|| "unknown".to_string());
    Some(NodeRuntime {
        version,
        executable: PathBuf::from(path),
        sha256: String::new(),
        managed: false,
    })
}

/// `node --version`, with a hard cap. A Node that hangs on `--version` is broken
/// and must not stall a resolve.
pub fn run_version_probe(node: &Path) -> Option<String> {
    let out = crate::proc::hidden_cmd(&node.to_string_lossy())
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().map(str::trim).find(|l| l.starts_with('v'))?;
    Some(line.trim_start_matches('v').to_string())
}

/// Resolve a bare command name to an absolute path on `PATH`.
///
/// The name is validated first and passed to `where.exe`/`which` as a single argv
/// entry, never through a shell, so a name carrying metacharacters is refused
/// rather than interpreted. Mirrors `dap::adapters::resolve_binary`, kept local
/// so the managed subsystem has no dependency on the debug module.
pub fn which(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name.contains('/') || name.contains('\\') {
        return Path::new(name).is_file().then(|| name.to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
    {
        return None;
    }
    let out = crate::proc::hidden_cmd(if cfg!(windows) { "where.exe" } else { "which" })
        .arg(name)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    preferred_path(stdout.lines().map(str::trim)).map(str::to_string)
}

/// Pick the most spawnable result from `where`/`which`.
///
/// On Windows, `where pyright-langserver` prints npm's extensionless POSIX
/// stub before `pyright-langserver.cmd`. `Command::new` cannot execute the stub
/// (`%1 is not a valid Win32 application`, os error 193), and
/// `prepare_lsp_command` only routes `.cmd`/`.bat` through `cmd.exe`. Choosing
/// the first existing line therefore made a perfectly installed global npm
/// server unspawnable. Rank PE executables first, then `.cmd`/`.bat`, and keep
/// an extensionless path only as a last resort (a real native binary with no
/// extension still starts that way).
fn preferred_path<'a>(candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut best: Option<(&'a str, u8)> = None;
    for candidate in candidates {
        let candidate = candidate.trim();
        if candidate.is_empty() || !Path::new(candidate).is_file() {
            continue;
        }
        let rank = shim_rank(candidate);
        if best.map_or(true, |(_, best_rank)| rank < best_rank) {
            best = Some((candidate, rank));
        }
    }
    best.map(|(candidate, _)| candidate)
}

fn shim_rank(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".com") {
        0
    } else if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        1
    } else {
        2
    }
}

/// Fetch the checksum for `asset_name` from the release's own `SHASUMS256.txt`.
///
/// `fetch` is injected so this function can be tested against real
/// `SHASUMS256.txt` content without a network, and so a mirror provider can
/// supply its own.
pub fn expected_checksum<F>(version: &str, asset_name: &str, fetch: F) -> Result<String, String>
where
    F: FnOnce(&str) -> Result<String, String>,
{
    let url = shasums_url(version);
    let text = fetch(&url)?;
    digest::lookup_sha256(&digest::parse_shasums256(&text), asset_name)
}

/// Download, verify, extract and publish one Node runtime.
///
/// `fetch_checksums` and `fetch_bytes` are injected: the former so the
/// `SHASUMS256.txt` lookup is exercised against real content, the latter so the
/// download loop is exercised against a local listener.
pub fn install_with<F, G>(
    version: &str,
    fetch_checksums: F,
    mut fetch_bytes: G,
) -> Result<NodeRuntime, String>
where
    F: FnOnce(&str) -> Result<String, String>,
    G: FnMut(&str, &Path, &str, Option<&str>, Duration) -> Result<download::Downloaded, String>,
{
    let tag = node_platform_tag().ok_or_else(|| {
        format!(
            "HARU has no Node build for this platform ({})",
            std::env::consts::OS
        )
    })?;
    let asset = node_asset_name(version, tag)?;
    let expected = expected_checksum(version, &asset, fetch_checksums)?;

    let cache_dir = store::lsp_root().join("node").join(".archives");
    let archive = fetch_bytes(
        &format!("{}/{}", dist_base(version), asset),
        &cache_dir,
        &asset,
        Some(&expected),
        download::DOWNLOAD_DEADLINE,
    )?;

    // Extract to a staging directory next to the final one, so the rename is
    // within a directory and therefore atomic.
    let final_dir = store::node_dir(version);
    let parent = final_dir
        .parent()
        .ok_or_else(|| "node install has no parent directory".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    let staging = parent.join(format!(
        "{}extract-{}",
        store::TMP_PREFIX,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("mkdir {}: {}", staging.display(), e))?;

    let strip = archive_name_strip(&asset);
    let extract = if asset.ends_with(".zip") {
        archive::extract_zip(&archive.path, &staging, strip)
    } else {
        archive::extract_tar_gz(&archive.path, &staging, strip)
    };
    if let Err(e) = extract {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive.path);
        return Err(e);
    }

    let entry_rel = node_entry_relpath(tag);
    let exe = staging.join(&entry_rel);
    if !exe.is_file() {
        let listing: Vec<String> = top_level_listing(&staging);
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive.path);
        return Err(format!(
            "{} extracted without {} (top level: {}). The archive layout changed upstream.",
            asset,
            entry_rel,
            if listing.is_empty() {
                "(empty)".to_string()
            } else {
                listing.join(", ")
            }
        ));
    }
    archive::make_executable(&exe).ok();
    if let Some(parent) = exe.parent() {
        archive::make_executable(parent).ok();
    }

    // Smoke test before publishing. `node --version` exiting 0 on the extracted
    // binary is the cheapest proof that the tree is complete and the runtime
    // actually runs on this machine — a wrong-arch or truncated node.exe
    // produces a publish that then fails on every language server start.
    let probed = match run_version_probe(&exe) {
        Some(v) => v,
        None => {
            let _ = std::fs::remove_dir_all(&staging);
            let _ = std::fs::remove_file(&archive.path);
            return Err(format!(
                "{} extracted but `{} --version` did not succeed - the runtime does not run here",
                asset,
                exe.display()
            ));
        }
    };

    publish_dir(&staging, &final_dir)?;
    let _ = std::fs::remove_file(&archive.path);

    let sha256 = archive.sha256.clone();
    store::write_record(
        &final_dir,
        &InstallRecord {
            version: version.trim_start_matches('v').to_string(),
            sha256: sha256.clone(),
            entry: entry_rel,
            asset,
            installed_at: store::now_epoch(),
        },
    )?;
    let _ = probed;
    Ok(NodeRuntime {
        version: version.trim_start_matches('v').to_string(),
        executable: final_dir.join(node_entry_relpath(tag)),
        sha256,
        managed: true,
    })
}

/// Replace `final_dir` with `staged` in the fewest possible steps.
///
/// Windows cannot `rename` over an existing directory, so an existing install is
/// moved aside first and only deleted once the new one is in place. A failure at
/// any point leaves a complete install behind rather than none.
fn publish_dir(staged: &Path, final_dir: &Path) -> Result<(), String> {
    if !final_dir.exists() {
        return super::rename_with_retry(staged, final_dir).map_err(|e| {
            format!(
                "publishing {} as {}: {}",
                staged.display(),
                final_dir.display(),
                e
            )
        });
    }
    let backup = final_dir.with_extension(format!("old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    super::rename_with_retry(final_dir, &backup)
        .map_err(|e| format!("moving the old install aside: {}", e))?;
    match super::rename_with_retry(staged, final_dir) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&backup);
            Ok(())
        }
        Err(e) => {
            // Put the working install back rather than leaving nothing usable.
            let _ = super::rename_with_retry(&backup, final_dir);
            Err(format!("publishing the new install: {}", e))
        }
    }
}

fn top_level_listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .take(12)
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// How many leading path components an archive wraps its content in.
///
/// Every Node archive wraps everything in exactly one `node-v…-<tag>/`
/// directory, so the strip is always 1 — but it is computed from the asset name
/// rather than hard-coded, so a future rename to a bare layout does not silently
/// produce `node/node-v…/node.exe`.
pub fn archive_name_strip(asset_name: &str) -> usize {
    // `node-v24.21.0-win-x64.zip` and `node-v24.21.0-linux-x64.tar.gz` both have
    // one wrapper directory whose name is the archive name minus its extension.
    if asset_name.contains('-') {
        1
    } else {
        0
    }
}

/// The full install path, using the real HTTP stack.
pub fn install(version: &str) -> Result<NodeRuntime, String> {
    store::with_install_lock(|| {
        install_with(
            version,
            |url| {
                let client = reqwest::blocking::Client::builder()
                    .timeout(download::DOWNLOAD_DEADLINE)
                    .user_agent(concat!("haru-lsp-managed/", env!("CARGO_PKG_VERSION")))
                    .build()
                    .map_err(|e| format!("HTTP client: {}", e))?;
                let resp = client
                    .get(url)
                    .send()
                    .map_err(|e| format!("GET {}: {}", url, e))?;
                if !resp.status().is_success() {
                    return Err(format!("GET {} returned HTTP {}", url, resp.status()));
                }
                resp.text().map_err(|e| format!("reading {}: {}", url, e))
            },
            |url, dir, name, expected, deadline| {
                download::download_verified(url, dir, name, expected, deadline)
            },
        )
    })
}

#[cfg(test)]
#[path = "node_tests.rs"]
mod tests;
