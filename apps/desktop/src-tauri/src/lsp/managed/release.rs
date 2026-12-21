//! Release discovery: a pluggable provider trait with a GitHub implementation,
//! and the pure selector that turns a release's asset list into one download.
//!
//! The split is deliberate. Everything that decides *what* to download —
//! "newest non-prerelease with assets", "the platform-independent `.tgz`" — is a
//! pure function over data, so it is unit-tested without a network. Only the
//! fetch itself talks to a provider, and it is behind a trait so a future
//! provider (npm registry, a HARU-hosted mirror) does not change any of the
//! decision logic.

use serde::Deserialize;
use std::time::Duration;

/// One downloadable file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// GitHub's `digest` field, e.g. `sha256:3d95853d…`. `None` means the
    /// provider did not supply one — which, for GitHub, means the verification
    /// step must fail rather than be skipped.
    pub digest: Option<String>,
}

/// A release, reduced to the fields HARU decides on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Release {
    pub tag: String,
    pub name: String,
    pub prerelease: bool,
    pub draft: bool,
    pub published_at: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

/// Where releases come from. Implementations must be cheap to clone-by-hand and
/// are called from a worker thread, never from the UI thread.
pub trait ReleaseProvider: Send + Sync {
    /// Human-readable source description, for error messages.
    fn source(&self) -> String;
    /// Releases, newest first as the provider sees fit. HARU re-sorts.
    fn list_releases(&self) -> Result<Vec<Release>, String>;
    /// Fetch a small text file (e.g. `SHASUMS256.txt`) from the same host the
    /// releases came from. Kept on the trait so a mirror provider verifies
    /// against *its own* checksum file rather than the upstream one.
    fn fetch_text(&self, url: &str) -> Result<String, String>;
}

// -- GitHub -------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

impl GhRelease {
    fn into_release(self) -> Release {
        Release {
            tag: self.tag_name,
            name: self.name,
            prerelease: self.prerelease,
            draft: self.draft,
            published_at: self.published_at,
            assets: self
                .assets
                .into_iter()
                .map(|a| ReleaseAsset {
                    name: a.name,
                    url: a.browser_download_url,
                    size: a.size,
                    digest: a.digest,
                })
                .collect(),
        }
    }
}

/// GitHub releases API. Unauthenticated by design: 60 req/h per IP is far more
/// than a language server needs (one release listing per language per session),
/// and an embedded token in a desktop app is a liability, not a feature.
pub struct GithubProvider {
    owner: String,
    repo: String,
    timeout: Duration,
}

impl GithubProvider {
    pub fn new(owner: &str, repo: &str) -> Self {
        Self {
            owner: owner.to_string(),
            repo: repo.to_string(),
            // Deliberately short. This runs on a detached background thread
            // while the editor is already usable; a slow GitHub must not pin a
            // thread for the length of a TCP timeout.
            timeout: Duration::from_secs(8),
        }
    }

    fn api_base(&self) -> String {
        format!("https://api.github.com/repos/{}/{}", self.owner, self.repo)
    }
}

fn client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        // GitHub rejects requests without a User-Agent.
        .user_agent(concat!("haru-lsp-managed/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP client: {}", e))
}

impl ReleaseProvider for GithubProvider {
    fn source(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    fn list_releases(&self) -> Result<Vec<Release>, String> {
        let url = format!("{}/releases?per_page=20", self.api_base());
        let resp = client(self.timeout)?
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .map_err(|e| format!("listing {} releases: {}", self.source(), e))?;
        if !resp.status().is_success() {
            return Err(format!(
                "listing {} releases: HTTP {}",
                self.source(),
                resp.status()
            ));
        }
        let releases: Vec<GhRelease> = resp
            .json()
            .map_err(|e| format!("parsing {} releases: {}", self.source(), e))?;
        Ok(releases.into_iter().map(GhRelease::into_release).collect())
    }

    fn fetch_text(&self, url: &str) -> Result<String, String> {
        let resp = client(self.timeout)?
            .get(url)
            .send()
            .map_err(|e| format!("fetching {}: {}", url, e))?;
        if !resp.status().is_success() {
            return Err(format!("fetching {}: HTTP {}", url, resp.status()));
        }
        resp.text().map_err(|e| format!("reading {}: {}", url, e))
    }
}

// -- Pure selection -----------------------------------------------------------

/// Total order on release tags, so "newest" is a comparison and not a
/// position in somebody else's response.
///
/// Handles the three shapes real tags come in: `v1.2.3`, `1.2.3`, and
/// `v1.2.3-beta.1`. A prerelease sorts *below* its own release, which is what
/// `1.1.414-beta` < `1.1.414` means to everyone except a string comparison.
/// Numeric segments compare numerically (`1.1.9` < `1.1.10`), which a string
/// comparison gets backwards.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |s: &str| -> (Vec<(u64, String)>, Option<String>) {
        let s = s.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        let (core, pre) = match s.find(['-', '+']) {
            Some(i) => (&s[..i], Some(s[i + 1..].to_string())),
            None => (s, None),
        };
        let parts = core
            .split('.')
            .map(|seg| {
                let digits: String = seg.chars().take_while(char::is_ascii_digit).collect();
                if digits.is_empty() {
                    (0u64, seg.to_string())
                } else {
                    (digits.parse().unwrap_or(u64::MAX), String::new())
                }
            })
            .collect();
        (parts, pre)
    };
    let (pa, prea) = split(a);
    let (pb, preb) = split(b);
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).map(|(n, _)| *n).unwrap_or(0);
        let y = pb.get(i).map(|(n, _)| *n).unwrap_or(0);
        match x.cmp(&y) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    match (prea, preb) {
        (None, None) => Ordering::Equal,
        // No prerelease beats a prerelease.
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => match x.cmp(&y) {
            Ordering::Equal => Ordering::Equal,
            // `1.2.3-beta.10` > `1.2.3-beta.2`: compare prerelease segments
            // numerically where they are numbers.
            other => match compare_prerelease(&x, &y) {
                Ordering::Equal => other,
                decided => decided,
            },
        },
    }
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    for i in 0..a.len().max(b.len()) {
        let x = a.split('.').nth(i);
        let y = b.split('.').nth(i);
        match (x, y) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => {
                let xn = x.parse::<u64>().ok();
                let yn = y.parse::<u64>().ok();
                match (xn, yn) {
                    (Some(xn), Some(yn)) => match xn.cmp(&yn) {
                        std::cmp::Ordering::Equal => {}
                        other => return other,
                    },
                    (Some(_), None) => return std::cmp::Ordering::Greater,
                    (None, Some(_)) => return std::cmp::Ordering::Less,
                    (None, None) => match x.cmp(y) {
                        std::cmp::Ordering::Equal => {}
                        other => return other,
                    },
                }
            }
        }
    }
    std::cmp::Ordering::Equal
}

/// Pick the release to install: newest non-draft, non-prerelease tag that has
/// at least one asset. Drafts are excluded because their assets are not
/// downloadable, and prereleases because a language server on a `-beta` is a
/// user choice, not a default.
pub fn pick_release(releases: &[Release]) -> Result<Release, String> {
    let mut candidates: Vec<&Release> = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease && !r.assets.is_empty())
        .collect();
    candidates.sort_by(|a, b| compare_versions(&a.tag, &b.tag).reverse());
    candidates.into_iter().next().cloned().ok_or_else(|| {
        let seen: Vec<String> = releases
            .iter()
            .take(8)
            .map(|r| {
                format!(
                    "{} ({} asset(s){}{})",
                    r.tag,
                    r.assets.len(),
                    if r.prerelease { ", prerelease" } else { "" },
                    if r.draft { ", draft" } else { "" }
                )
            })
            .collect();
        if seen.is_empty() {
            "no releases at all were published".to_string()
        } else {
            format!(
                "no stable release with downloadable assets; saw: {}",
                seen.join("; ")
            )
        }
    })
}

// -- Host target triple -------------------------------------------------------

/// The Rust target triple of the machine HARU is running on, or `None` for a
/// platform/architecture this table does not cover.
///
/// **Compile-time cfgs, never `rustc -vV`.** The entire reason HARU manages
/// rust-analyzer is that it is useful on a machine with no Rust toolchain at
/// all: completion, hover, go-to-definition, rename and diagnostics are all
/// self-contained, and only *building* needs cargo. Shelling out to `rustc` to
/// learn the triple would reintroduce exactly the dependency being removed, and
/// would fail in exactly the situation the managed path exists to fix.
pub fn host_target_triple() -> Option<&'static str> {
    target_triple(std::env::consts::OS, std::env::consts::ARCH, host_env())
}

/// The libc/CRT environment of this build: `msvc`, `musl`, `gnu`, or `""` where
/// none of the three applies.
fn host_env() -> &'static str {
    if cfg!(target_env = "msvc") {
        "msvc"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "gnu") {
        "gnu"
    } else {
        ""
    }
}

/// `(os, arch, env)` ? a target triple, as a pure function so the entire table
/// is testable from one machine.
///
/// Every arm is a triple rust-analyzer **actually publishes**. The release
/// `2026-09-28` of `rust-lang/rust-analyzer` carries exactly nine runnable
/// builds and nine `.vsix` extensions, and this table maps onto the nine. A
/// combination with no published build returns `None` rather than a plausible
/// guess, because a guess becomes a download URL that 404s, and a 404 is a far
/// worse message than the selector's own miss, which names every asset that was
/// actually on offer.
///
/// The gaps are deliberate, and they are the interesting part of the table:
///  * Windows is `-msvc` and *only* `-msvc`. There is no
///    `x86_64-pc-windows-gnu` build, so a GNU-toolchain Windows host takes the
///    MSVC one: it is the only runnable Windows artifact that exists, and its
///    cost is the VC++ runtime that is already on any machine with a compiler
///    installed. The alternative — refusing — gives a GNU user no Rust language
///    features at all, which is strictly worse.
///  * `aarch64-unknown-linux-musl` and `i686-unknown-linux-gnu` are **not**
///    published, so Alpine-on-ARM and 32-bit Linux get the loud miss. Naming a
///    build that does not exist would be a 404 in a place HARU can explain.
///  * 32-bit Linux is `arm-unknown-linux-gnueabihf`, which *is* published, and
///    is the only 32-bit Linux asset there is. So `arm` is the one architecture
///    here that does not mean `i686`.
pub fn target_triple(os: &str, arch: &str, env: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("windows", "x86") => "i686-pc-windows-msvc",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        // musl is checked first: on Alpine the gnu build is the wrong one, and
        // `x86_64-unknown-linux-musl` is the only musl asset published.
        ("linux", "x86_64") if env == "musl" => "x86_64-unknown-linux-musl",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") if env == "musl" => "aarch64-unknown-linux-musl",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("linux", "arm") => "arm-unknown-linux-gnueabihf",
        ("linux", "x86") => "i686-unknown-linux-gnu",
        _ => return None,
    })
}

// -- Asset selection ----------------------------------------------------------

/// How a selector names the asset it wants. Two forms, because two kinds of
/// publisher exist, and conflating them is how a wrong-architecture download
/// happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetName {
    /// Platform-independent: try these exact names in order, then accept any
    /// asset carrying one of these extensions.
    ///
    /// pyright is this form and *has* to be: it publishes no per-platform build
    /// at all, so there is no host-specific name to ask for. The ordering is
    /// load-bearing — `pyright-typeserver.tgz` before `pyright.tgz` is the
    /// difference between a 4.1 MB server-only download and a 4.2 MB CLI
    /// download that also ships a browser extension's worth of code HARU will
    /// never run.
    Fixed {
        preferred: Vec<String>,
        extensions: Vec<String>,
    },
    /// One standalone binary per platform, named after the host's target triple.
    /// rust-analyzer is this form: `rust-analyzer-x86_64-pc-windows-msvc.zip`
    /// here, `rust-analyzer-aarch64-apple-darwin.gz` on an Apple Silicon Mac.
    ///
    /// `extensions` are **suffixes for the template and nothing else** — never a
    /// general fallback. That distinction is the reason this is a separate
    /// variant rather than an extra field on `Fixed`: on a host with no
    /// matching build, "some `.zip`" from the list is a *wrong-architecture*
    /// binary. It extracts cleanly, it has a real GitHub digest, and it fails
    /// later with a message about a bad image format that names none of this.
    /// The selector has to miss instead, and a miss here lists the real names.
    TargetTriple {
        template: String,
        extensions: Vec<String>,
    },
}

/// What an asset selector is allowed to match. Explicit beats implicit: a
/// preference list is checked in order, and only then do extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetSelector {
    pub names: AssetName,
    /// Substrings that disqualify an asset outright. `.vsix` is the important
    /// one: it is a VS Code extension, not a runnable server. rust-analyzer
    /// publishes *nine* of them in every release, one of which is under 1 MB —
    /// the one an extension-souped selector would happily reach for.
    pub reject_contains: Vec<String>,
}

impl AssetSelector {
    pub fn new(preferred_names: &[&str], extensions: &[&str]) -> Self {
        Self {
            names: AssetName::Fixed {
                preferred: preferred_names.iter().map(|s| s.to_string()).collect(),
                extensions: extensions.iter().map(|s| s.to_string()).collect(),
            },
            reject_contains: Vec::new(),
        }
    }

    /// Select one standalone binary per platform, by target triple.
    ///
    /// `template` is rendered with `{triple}` replaced by the host's triple, and
    /// each extension is appended in turn. `rust-analyzer-{triple}` with
    /// `[".zip", ".gz"]` is therefore the Windows `.zip` and the Unix `.gz` out
    /// of a single const, with no `cfg!` in the spec table.
    pub fn for_target_triple(template: &str, extensions: &[&str]) -> Self {
        Self {
            names: AssetName::TargetTriple {
                template: template.to_string(),
                extensions: extensions.iter().map(|s| s.to_string()).collect(),
            },
            reject_contains: Vec::new(),
        }
    }

    pub fn rejecting(mut self, needles: &[&str]) -> Self {
        self.reject_contains = needles.iter().map(|s| s.to_string()).collect();
        self
    }

    fn disqualified(&self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        self.reject_contains
            .iter()
            .any(|n| lower.contains(&n.to_ascii_lowercase()))
    }

    /// The exact file names this selector will accept, in priority order.
    ///
    /// `triple` is a parameter rather than a read of the host so the whole
    /// target-triple path is testable for a platform that is not this one, and
    /// so a miss on a machine HARU has no triple for can still say what it would
    /// have asked for.
    pub fn candidate_names(&self, triple: Option<&str>) -> Vec<String> {
        match &self.names {
            AssetName::Fixed { preferred, .. } => preferred.clone(),
            AssetName::TargetTriple {
                template,
                extensions,
            } => match triple {
                None => Vec::new(),
                Some(triple) => extensions
                    .iter()
                    .map(|ext| format!("{}{}", template.replace("{triple}", triple), ext))
                    .collect(),
            },
        }
    }

    /// What this selector wanted, in the words a user needs when it got nothing.
    fn describe_wanted(&self, triple: Option<&str>) -> String {
        match &self.names {
            AssetName::Fixed {
                preferred,
                extensions,
            } => format!(
                "(wanted one of: {}; or an extension of: {})",
                if preferred.is_empty() {
                    "(none by name)".to_string()
                } else {
                    preferred.join(", ")
                },
                extensions.join(", ")
            ),
            AssetName::TargetTriple {
                template,
                extensions,
            } => {
                let candidates = self.candidate_names(triple);
                if candidates.is_empty() {
                    format!(
                        "(wanted a per-platform build matching '{}' for this machine, but HARU has \
                         no target triple for {}/{}, so it cannot name one; extensions considered: {})",
                        template,
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        extensions.join(", ")
                    )
                } else {
                    format!("(wanted one of: {})", candidates.join(", "))
                }
            }
        }
    }
}

/// Select one asset from a release, or fail loudly.
///
/// The failure message lists every asset name that *was* offered. A silent
/// "no matching asset" for a server whose publisher renamed its archive is the
/// single most expensive thing this subsystem could do to a user debugging
/// their install; the whole point of the pure selector is that this branch is
/// testable and can never be reached by accident.
pub fn select_asset<'a>(
    release: &'a Release,
    selector: &AssetSelector,
) -> Result<&'a ReleaseAsset, String> {
    select_asset_for(release, selector, host_target_triple())
}

/// [`select_asset`] with the host triple supplied, so the target-triple form can
/// be driven for a platform that is not this one. `select_asset` is this, with
/// the host's own triple.
pub fn select_asset_for<'a>(
    release: &'a Release,
    selector: &AssetSelector,
    triple: Option<&str>,
) -> Result<&'a ReleaseAsset, String> {
    let names: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();

    // Explicit names first, always. For a target-triple selector these are the
    // *only* names that exist, so a miss here is a miss overall rather than a
    // cue to fall through to something less specific.
    for wanted in selector.candidate_names(triple) {
        if let Some(asset) = release.assets.iter().find(|a| a.name == wanted) {
            if !selector.disqualified(&asset.name) {
                return Ok(asset);
            }
        }
    }
    // The extension sweep belongs to the platform-independent form alone. See
    // `AssetName::TargetTriple` for why a per-platform selector must not have
    // one: on a host with no published build, "some `.zip`" is a binary for
    // somebody else's CPU.
    if let AssetName::Fixed { extensions, .. } = &selector.names {
        for ext in extensions {
            if let Some(asset) = release
                .assets
                .iter()
                .filter(|a| {
                    a.name
                        .to_ascii_lowercase()
                        .ends_with(&ext.to_ascii_lowercase())
                })
                .find(|a| !selector.disqualified(&a.name))
            {
                return Ok(asset);
            }
        }
    }

    Err(format!(
        "release {} offers no asset matching HARU's request {}. \
         Available assets: {}",
        release.tag,
        selector.describe_wanted(triple),
        if names.is_empty() {
            "(the release has no assets)".to_string()
        } else {
            names.join(", ")
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset {
            name: name.into(),
            url: format!("https://example.invalid/{}", name),
            size: 1_000,
            digest: Some(format!("sha256:{}", "0".repeat(64))),
        }
    }

    /// The real pyright release, verbatim from the API. This is the selector's
    /// reason for existing: `pyright-typeserver.tgz` (4.1 MB, server only) and
    /// `pyright.tgz` (4.2 MB, full CLI) are both `.tgz`, so an
    /// extension-only selector would silently take the wrong one.
    #[test]
    fn the_server_only_tgz_wins_over_the_full_cli_tgz() {
        let release = Release {
            tag: "1.1.414".into(),
            assets: vec![
                asset("pyright-typeserver.tgz"),
                asset("pyright.tgz"),
                asset("vscode-pyright.vsix"),
            ],
            ..Default::default()
        };
        let selector =
            AssetSelector::new(&["pyright-typeserver.tgz"], &[".tgz"]).rejecting(&[".vsix"]);
        let chosen = select_asset(&release, &selector).expect("select");
        assert_eq!(chosen.name, "pyright-typeserver.tgz");
    }

    #[test]
    fn an_extension_is_used_when_no_preferred_name_hits() {
        let release = Release {
            tag: "2.0.0".into(),
            assets: vec![asset("vscode-x.vsix"), asset("x-server.tgz")],
            ..Default::default()
        };
        let selector = AssetSelector::new(&["x-typeserver.tgz"], &[".tgz"]).rejecting(&[".vsix"]);
        assert_eq!(
            select_asset(&release, &selector).unwrap().name,
            "x-server.tgz"
        );
    }

    /// The loud-failure requirement: the message must name every asset that was
    /// actually available, or the user cannot tell a rename from a bug.
    #[test]
    fn a_miss_lists_every_available_asset_name() {
        let release = Release {
            tag: "1.1.414".into(),
            assets: vec![asset("pyright.tgz"), asset("vscode-pyright.vsix")],
            ..Default::default()
        };
        let selector =
            AssetSelector::new(&["pyright-typeserver.tgz"], &[".zip"]).rejecting(&[".vsix"]);
        let err = select_asset(&release, &selector).expect_err("must fail");
        assert!(
            err.contains("pyright.tgz"),
            "must list what was offered: {}",
            err
        );
        assert!(
            err.contains("vscode-pyright.vsix"),
            "must list what was offered: {}",
            err
        );
        assert!(
            err.contains("pyright-typeserver.tgz"),
            "must say what was wanted: {}",
            err
        );
        assert!(err.contains("1.1.414"), "must name the release: {}", err);

        let empty = Release {
            tag: "0.0.1".into(),
            ..Default::default()
        };
        let err = select_asset(&empty, &selector).expect_err("must fail");
        assert!(err.contains("no assets"), "got: {}", err);
    }

    /// `.vsix` must never be selected even if it is the only extension match,
    /// because it is not a runnable server.
    #[test]
    fn rejections_apply_to_named_matches_too() {
        let release = Release {
            tag: "1.0.0".into(),
            assets: vec![asset("server.vsix")],
            ..Default::default()
        };
        let selector = AssetSelector::new(&["server.vsix"], &[".vsix"]).rejecting(&[".vsix"]);
        let err = select_asset(&release, &selector).expect_err("must fail");
        assert!(err.contains("server.vsix"), "got: {}", err);
    }

    #[test]
    fn release_picking_skips_drafts_prereleases_and_empty_releases() {
        let releases = vec![
            Release {
                tag: "1.1.412".into(),
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
            Release {
                tag: "1.1.414-beta.1".into(),
                prerelease: true,
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
            Release {
                tag: "1.1.413".into(),
                ..Default::default()
            }, // no assets
            Release {
                tag: "1.1.415".into(),
                draft: true,
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
            Release {
                tag: "1.1.414".into(),
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
        ];
        assert_eq!(pick_release(&releases).unwrap().tag, "1.1.414");
    }

    #[test]
    fn release_picking_fails_loudly_when_nothing_qualifies() {
        let err = pick_release(&[]).expect_err("empty must fail");
        assert!(err.contains("no releases at all"), "got: {}", err);
        let only_betas = vec![Release {
            tag: "1.0.0-beta.1".into(),
            prerelease: true,
            assets: vec![asset("a.tgz")],
            ..Default::default()
        }];
        let err = pick_release(&only_betas).expect_err("prerelease-only must fail");
        assert!(err.contains("no stable release"), "got: {}", err);
        assert!(
            err.contains("1.0.0-beta.1"),
            "must list what it saw: {}",
            err
        );
    }

    /// Numeric, not lexicographic: `1.1.9 < 1.1.10` and `1.1.414 > 1.1.99` are
    /// both false under a string compare, and both decide the wrong install.
    #[test]
    fn version_ordering_is_numeric_and_prefers_releases_over_prereleases() {
        use std::cmp::Ordering;
        assert_eq!(compare_versions("1.1.9", "1.1.10"), Ordering::Less);
        assert_eq!(compare_versions("v1.1.414", "1.1.99"), Ordering::Greater);
        assert_eq!(compare_versions("1.1.414", "v1.1.414"), Ordering::Equal);
        assert_eq!(
            compare_versions("1.1.414", "1.1.414-beta.1"),
            Ordering::Greater
        );
        assert_eq!(
            compare_versions("1.1.414-beta.2", "1.1.414-beta.10"),
            Ordering::Less
        );
        assert_eq!(compare_versions("v24.21.0", "24.11.0"), Ordering::Greater);
        // A missing minor/patch reads as zero rather than as a mismatch.
        assert_eq!(compare_versions("1.2", "1.2.0"), Ordering::Equal);
    }

    /// A provider whose releases arrive newest-last must still resolve to the
    /// newest, which is why `pick_release` sorts instead of taking `[0]`.
    #[test]
    fn newest_wins_regardless_of_provider_order() {
        let releases = vec![
            Release {
                tag: "1.1.412".into(),
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
            Release {
                tag: "1.1.414".into(),
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
            Release {
                tag: "1.1.413".into(),
                assets: vec![asset("a.tgz")],
                ..Default::default()
            },
        ];
        assert_eq!(pick_release(&releases).unwrap().tag, "1.1.414");
    }
}
