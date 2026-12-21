//! Managed language-server packages.
//!
//! Where [`node`](super::node) is the runtime, this is the program it runs. A
//! provider lists releases, a pure selector picks one archive, the archive is
//! verified against GitHub's asset `digest`, and the result is extracted to
//! `~/.haru/lsp/<lang>/<version>/` and launched.
//!
//! There are two shapes, and the difference is the difference between "needs a
//! toolchain" and "does not":
//!
//!  * **Node-hosted** — pyright is the worked example, and the reason the managed
//!    Node runtime exists at all: it publishes **no** platform binaries. Its
//!    release assets are
//!
//!    ```text
//!    pyright-typeserver.tgz   4,140,319   the server only — what HARU wants
//!    pyright.tgz              4,226,827   the full CLI, which also ships the CLI
//!    vscode-pyright.vsix      6,179,474   a VS Code extension, not runnable
//!    ```
//!
//!    Both `.tgz` files match a `.tgz` selector, so the preference for
//!    `pyright-typeserver.tgz` is what keeps the download server-only — and the
//!    `.vsix` rejection is what keeps a browser extension out of `~/.haru`.
//!    It launches as `node <lang>/<version>/<entry> --stdio`.
//!
//!  * **Native** — rust-analyzer publishes one standalone binary per platform,
//!    named by target triple, with a `digest` on every asset. The archive *is*
//!    the program: it is executed directly, with no runtime, no entry-point
//!    argument and no interpreter. The asset is `.zip` on Windows and a bare
//!    `.gz` holding a raw executable on Unix, which is not a tarball.
//!
//! The selector carries both forms — see [`AssetName`] in
//! [`release`](super::release) — because "a platform-independent archive" and
//! "the build for this machine" are different questions and answering one with
//! the other's strategy is how a Windows user gets a Darwin binary.

use super::archive;
use super::digest;
use super::download;
use super::node;
use super::release::{select_asset, AssetSelector, GithubProvider, Release, ReleaseProvider};
use super::store::{self, InstallRecord};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One language HARU can install for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSpec {
    /// Matches the `language_id` in `default_lsp_configs()`.
    pub id: &'static str,
    pub label: &'static str,
    /// GitHub `owner/repo`.
    pub repo: (&'static str, &'static str),
    /// Asset names to try, in order, before falling back to extensions. Ignored
    /// when `target_triple_template` is set — a per-platform server has no
    /// platform-independent name to prefer.
    pub preferred_assets: &'static [&'static str],
    /// Extensions to accept, in order. For a target-triple spec these are
    /// suffixes for the template (`.zip` on Windows, `.gz` on Unix), not a
    /// general fallback.
    pub extensions: &'static [&'static str],
    /// An asset-name template rendered against the host's target triple, e.g.
    /// `rust-analyzer-{triple}`. `Some` for a server that publishes one
    /// standalone binary per platform; `None` for the platform-independent form.
    ///
    /// A single `preferred_assets` list cannot express "the build for *this*
    /// machine": the correct name is a function of the host, and guessing one
    /// gives a 404 on every Mac. This is the extension that makes the next
    /// native server — gopls, a shell-script-based server — one more `const`.
    pub target_triple_template: Option<&'static str>,
    /// Substrings that disqualify an asset. `.vsix` is the important one: a VS
    /// Code extension is not a runnable server, and rust-analyzer publishes nine
    /// of them per release.
    pub reject_contains: &'static [&'static str],
    /// Entry point inside the extracted tree, relative to the version
    /// directory. For a Node-hosted server this is what gets `node`-ed; for a
    /// native one it is the program itself. See [`ServerSpec::entry_file_name`]
    /// for the executable suffix.
    pub entry: &'static str,
    /// How many leading path components the archive wraps its content in.
    /// npm packages use 1 (`package/`). A per-platform binary archive uses 0 —
    /// rust-analyzer's zip holds `rust-analyzer.exe` and `rust_analyzer.pdb` at
    /// its root, with no wrapper directory at all.
    pub strip: usize,
    /// Extra arguments appended after the entry point.
    pub args: &'static [&'static str],
    /// Whether this server needs the managed Node runtime. False means the
    /// archive *is* the program: it is executed directly, with no runtime, no
    /// entry-point argument, and no interpreter on the command line.
    pub needs_node: bool,
}

impl ServerSpec {
    fn selector(&self) -> AssetSelector {
        let base = match self.target_triple_template {
            Some(template) => AssetSelector::for_target_triple(template, self.extensions),
            None => AssetSelector::new(self.preferred_assets, self.extensions),
        };
        base.rejecting(self.reject_contains)
    }

    /// Arguments after the entry point, owned so they can join a `Vec<String>`.
    pub fn trailing_args(&self) -> Vec<String> {
        self.args.iter().map(|a| a.to_string()).collect()
    }

    /// The entry point's file name on this platform.
    ///
    /// A native server's program is named without an extension in the spec and
    /// takes the platform's executable suffix here — `rust-analyzer.exe` on
    /// Windows, `rust-analyzer` on Unix — because that is the only name the
    /// archive contains, on both sides. The suffix is added only when the entry
    /// carries no extension of its own: an entry that already has one
    /// (`some-server.sh`) is run by its shebang, and appending `.exe` to it would
    /// look for a file that does not exist.
    pub fn entry_file_name(&self) -> String {
        if Path::new(self.entry).extension().is_some() {
            return self.entry.to_string();
        }
        format!("{}{}", self.entry, std::env::consts::EXE_SUFFIX)
    }
}

/// pyright's LSP entry point, confirmed by reading the real
/// `pyright-typeserver.tgz`: the archive root holds `package.json`,
/// `pyright-typeserver.js` (a five-line shim requiring `./dist/pyright-typeserver`)
/// and `dist/`. Stripping the `package/` wrapper puts `pyright-typeserver.js`
/// at the top of the version directory.
///
/// `--stdio` is mandatory: the server calls `createConnection()` with no
/// arguments otherwise and dies with `Error: Connection input stream is not set`.
pub const PYRIGHT: ServerSpec = ServerSpec {
    id: "python",
    label: "Python (pyright)",
    repo: ("microsoft", "pyright"),
    preferred_assets: &["pyright-typeserver.tgz"],
    extensions: &[".tgz"],
    target_triple_template: None,
    reject_contains: &[".vsix", "pyright.tgz"],
    entry: "pyright-typeserver.js",
    strip: 1,
    args: &["--stdio"],
    needs_node: true,
};

/// rust-analyzer, as a **managed per-platform binary** rather than as a rustup
/// component. The distinction is the whole point of this entry.
///
/// What went wrong before: HARU ran `rust-analyzer` off `PATH`, found a rustup
/// proxy shim at `~/.cargo/bin/rust-analyzer.exe` whose component was not
/// installed, and reported the process failing to start. Then it told the user
/// the server "cannot be installed automatically … is built with cargo, which is
/// not on this machine". Every clause of that was wrong. `cargo` and `rustup`
/// were both installed, and the shim exits in milliseconds with
/// `error: Unknown binary 'rust-analyzer.exe' in official toolchain
/// 'stable-x86_64-pc-windows-gnu'`. Worse, the advice was to install a 300 MB
/// Rust toolchain for features that need no toolchain at all: rust-analyzer is a
/// self-contained binary, and completion, hover, go-to-definition, rename and
/// diagnostics all work with zero Rust installed. Only *building* needs cargo,
/// and that is the agent harness's problem, not the language server's.
///
/// The release `2026-09-28` of `rust-lang/rust-analyzer` publishes nine runnable
/// builds plus nine `.vsix` extensions:
///
/// ```text
/// rust-analyzer-x86_64-pc-windows-msvc.zip          17,503,766   ? Windows x64
/// rust-analyzer-aarch64-pc-windows-msvc.zip         15,660,544   ? Windows ARM64
/// rust-analyzer-i686-pc-windows-msvc.zip            15,293,780
/// rust-analyzer-x86_64-unknown-linux-gnu.gz         14,835,035   ? Linux x64
/// rust-analyzer-aarch64-unknown-linux-gnu.gz        14,314,512   ? Linux ARM64
/// rust-analyzer-x86_64-unknown-linux-musl.gz        14,987,415   ? Alpine x64
/// rust-analyzer-arm-unknown-linux-gnueabihf.gz      15,203,112
/// rust-analyzer-x86_64-apple-darwin.gz              14,594,019   ? macOS Intel
/// rust-analyzer-aarch64-apple-darwin.gz             13,856,760   ? Apple Silicon
/// rust-analyzer-{alpine-x64,darwin-arm64,darwin-x64,linux-arm64,linux-armhf,
///                linux-x64,win32-arm64,win32-x64}.vssix                ? not runnable
/// rust-analyzer-no-server.vsix                         921,792   ? not runnable
/// ```
///
/// Every runnable asset carries a GitHub `digest`, so verification is available
/// and `plan_download` requires it. Four things in this spec are load-bearing:
///
///  * `target_triple_template` picks by host triple, because one
///    `preferred_assets` list cannot name a per-machine build.
///  * `extensions: [".zip", ".gz"]` is the *format* difference: the Windows
///    assets are zips, the Unix ones are bare gzips. Only one of the two exists
///    per platform, so the order is a convenience, not a preference.
///  * `reject_contains: [".vsix"]` — nine of the eighteen assets are VS Code
///    extensions, and `rust-analyzer-no-server.vsix` is under a megabyte, so a
///    selector that reached for "the small one" would be wrong twice over.
///  * `needs_node: false` — the archive *is* the program. It speaks LSP over
///    stdio by default, so there is no `--stdio`, no `node`, and no interpreter
///    on the command line.
///
/// `strip: 0`, verified by listing the published zip: `rust-analyzer.exe` (38.4
/// MB) and `rust_analyzer.pdb` (14.4 MB) sit at its root with no wrapper
/// directory.
pub const RUST_ANALYZER: ServerSpec = ServerSpec {
    id: "rust",
    label: "Rust (rust-analyzer)",
    repo: ("rust-lang", "rust-analyzer"),
    preferred_assets: &[],
    extensions: &[".zip", ".gz"],
    target_triple_template: Some("rust-analyzer-{triple}"),
    reject_contains: &[".vsix"],
    entry: "rust-analyzer",
    strip: 0,
    // No `--stdio`: rust-analyzer's default transport is stdio, and it is a
    // compiled binary with no runtime to hand a flag to.
    args: &[],
    needs_node: false,
};

/// clangd for C and C++.
///
/// The Windows archive is `clangd-windows-<version>.zip`; its contents sit under
/// `clangd_<version>/bin/clangd.exe`, hence `strip: 2`. `preferred_assets` is
/// empty on purpose: the version is in the name, so the extension sweep is the
/// only selector that survives a release. The rejects keep the indexing-tools
/// archive (also a `.zip`) and the Unix builds out.
pub const CLANGD_C: ServerSpec = ServerSpec {
    id: "c",
    label: "C (clangd)",
    repo: ("clangd", "clangd"),
    preferred_assets: &[],
    extensions: &[".zip"],
    target_triple_template: None,
    reject_contains: &["indexing", "linux", "mac", "debug-symbols"],
    entry: "clangd",
    strip: 2,
    args: &[],
    needs_node: false,
};

pub const CLANGD_CPP: ServerSpec = ServerSpec {
    id: "cpp",
    label: "C++ (clangd)",
    repo: ("clangd", "clangd"),
    preferred_assets: &[],
    extensions: &[".zip"],
    target_triple_template: None,
    reject_contains: &["indexing", "linux", "mac", "debug-symbols"],
    entry: "clangd",
    strip: 2,
    args: &[],
    needs_node: false,
};

/// OmniSharp for C#. The Windows x64 archive is self-contained and ships
/// `OmniSharp.exe` at its root; `-lsp` is what makes it speak LSP over stdio.
pub const OMNISHARP: ServerSpec = ServerSpec {
    id: "csharp",
    label: "C# (OmniSharp)",
    repo: ("OmniSharp", "omnisharp-roslyn"),
    preferred_assets: &[],
    extensions: &[".zip"],
    target_triple_template: None,
    reject_contains: &["http", "linux", "osx", "arm64", "x86", "debug"],
    entry: "OmniSharp",
    strip: 0,
    args: &["-lsp"],
    needs_node: false,
};

/// The managed table. Ids must exist as `language_id`s in
/// `default_lsp_configs()`; `tests::table_matches_configs` asserts it.
pub fn managed_servers() -> Vec<ServerSpec> {
    vec![PYRIGHT, RUST_ANALYZER, CLANGD_C, CLANGD_CPP, OMNISHARP]
}

/// A spec by language id.
pub fn spec_for(id: &str) -> Option<ServerSpec> {
    managed_servers().into_iter().find(|s| s.id == id)
}

/// Whether HARU can install this one itself, rather than via npm or manually.
pub fn is_managed(id: &str) -> bool {
    spec_for(id).is_some()
}

/// What a resolve produced: the program to spawn, its arguments, and which
/// version they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBinary {
    pub language: String,
    pub version: String,
    /// The program to execute.
    ///
    /// Both server shapes collapse into one field on purpose, because
    /// [`command`](Self::command) is the only thing that has to know the
    /// difference. For a Node-hosted server this is the managed `node`
    /// executable and `args` leads with the JS entry point; for a native server
    /// it *is* the extracted binary and `args` holds only the spec's own flags.
    /// Two fields (`runtime` + `entry`) could not express the second case without
    /// one of them lying, and a lie here is a language server that never starts.
    pub program: PathBuf,
    /// Arguments after the program: the entry point for a Node-hosted server,
    /// then the spec's trailing args; the spec's trailing args alone for a native
    /// one. Never contains the program's own path.
    pub args: Vec<String>,
    /// False when this came from a user-configured absolute path (the escape
    /// hatch), in which case nothing was verified.
    pub managed: bool,
}

impl ServerBinary {
    /// `(program, args)` — the spawnable pair, which is the shape
    /// `LspServerConfig` already has.
    pub fn command(&self) -> (String, Vec<String>) {
        (
            self.program.to_string_lossy().into_owned(),
            self.args.clone(),
        )
    }
}

/// Everything the caller needs to spawn, from an installed tree.
///
/// `runtime` is the Node runtime a Node-hosted server would be launched with, and
/// is ignored by a native one. That is the point: an installed rust-analyzer
/// must be usable on a machine with no Node at all, and threading a runtime
/// through this function as a requirement is exactly what would prevent it.
pub fn binary_from_tree(
    spec: ServerSpec,
    lang: &str,
    installed: &store::Installed,
    runtime: Option<&node::NodeRuntime>,
) -> Option<ServerBinary> {
    // A Node-hosted server with no runtime cannot be spawned, so a tree without
    // one is not a usable install. Returning `None` here keeps `installed_binary`
    // from reporting a working server on a machine that has no way to run it.
    if spec.needs_node && runtime.is_none() {
        return None;
    }
    let entry = installed.record.resolves(&installed.dir)?;
    let mut args = Vec::new();
    let program = match runtime {
        // A Node-hosted server is `node <entry> <spec args>`, so the entry point
        // leads its arguments and the program is the interpreter.
        Some(rt) => {
            args.push(entry.to_string_lossy().into_owned());
            rt.executable.clone()
        }
        // A native server is `<entry> <spec args>`. The binary is the program, so
        // its path is not also an argument.
        None => entry,
    };
    args.extend(spec.trailing_args());
    Some(ServerBinary {
        language: lang.to_string(),
        version: installed.version.clone(),
        program,
        args,
        managed: true,
    })
}

/// Newest installed version that has a manifest whose entry exists. `runtime` is
/// the Node runtime in use, or `None` on a machine that has none — which is a
/// native server's normal case, not a degraded one.
pub fn installed_binary(lang: &str, runtime: Option<&node::NodeRuntime>) -> Option<ServerBinary> {
    let spec = spec_for(lang)?;
    for entry in store::installed_server_versions(lang) {
        if let Some(binary) = binary_from_tree(spec, lang, &entry, runtime) {
            return Some(binary);
        }
    }
    None
}

/// The previously downloaded version, for the fallback path when an upgrade
/// fails. Same lookup as [`installed_binary`] — the fallback *is* "the newest
/// thing already on disk", which is why one function serves both.
pub fn fallback_binary(lang: &str, runtime: Option<&node::NodeRuntime>) -> Option<ServerBinary> {
    installed_binary(lang, runtime)
}

/// Resolve the download plan for `spec`: which release, which asset, what
/// checksum to verify against. Split out because every step is fallible for a
/// different reason and each failure deserves its own message.
pub fn plan_download(
    provider: &dyn ReleaseProvider,
    spec: ServerSpec,
) -> Result<DownloadPlan, String> {
    let releases = provider.list_releases()?;
    let release: Release = super::release::pick_release(&releases)?;
    let asset = select_asset(&release, &spec.selector())?;
    // `digest_required`: GitHub supplies a digest for these releases, so its
    // absence means verification is impossible and the download must not happen.
    let sha256 = digest::parse_asset_digest(asset.digest.as_deref())?;
    Ok(DownloadPlan {
        version: release.tag.clone(),
        asset_name: asset.name.clone(),
        url: asset.url.clone(),
        sha256,
        size: asset.size,
    })
}

/// A fully-resolved download, before any bytes move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadPlan {
    pub version: String,
    pub asset_name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// Download, verify, extract, smoke-test and publish one server package.
///
/// `fetch_bytes` is injected so the whole path can be tested against a local
/// fixture without a network. `runtime` is `None` for a native server, which is
/// not a missing input but the whole point of `needs_node: false`.
pub fn install_with<F>(
    spec: ServerSpec,
    plan: &DownloadPlan,
    runtime: Option<&node::NodeRuntime>,
    fetch_bytes: F,
) -> Result<ServerBinary, String>
where
    F: FnOnce(&str, &Path, &str, Option<&str>, Duration) -> Result<download::Downloaded, String>,
{
    if spec.needs_node {
        let Some(rt) = runtime else {
            return Err(format!(
                "{} needs a Node runtime and none is available",
                spec.label
            ));
        };
        if !rt.executable.is_file() {
            return Err(format!(
                "{} needs a Node runtime and {} does not exist",
                spec.label,
                rt.executable.display()
            ));
        }
    }

    let final_dir = store::server_dir(spec.id, &plan.version);
    let parent = final_dir
        .parent()
        .ok_or_else(|| format!("{} install has no parent directory", spec.label))?;
    std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    let cache_dir = store::lsp_root()
        .join(store::sanitize_component(spec.id))
        .join(".archives");

    let archive_file = fetch_bytes(
        &plan.url,
        &cache_dir,
        &plan.asset_name,
        Some(&plan.sha256),
        download::DOWNLOAD_DEADLINE,
    )?;

    let staging = parent.join(format!(
        "{}extract-{}",
        store::TMP_PREFIX,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("mkdir {}: {}", staging.display(), e))?;

    let entry_name = spec.entry_file_name();
    let extract = if plan.asset_name.ends_with(".zip") {
        archive::extract_zip(&archive_file.path, &staging, spec.strip)
    } else if is_bare_gz(&plan.asset_name) {
        // A bare `.gz` is a gzipped *single file*, not a tarball: rust-analyzer's
        // Unix assets are a 41.8 MB raw ELF. The gzip format carries no entry
        // name, so the spec's entry supplies it — hence no `strip` and no
        // candidates to search. `0o755` because a gzipped file arrives with no
        // permission bits, and a server extracted without `+x` fails at exec
        // with a bare "permission denied".
        archive::extract_gz(&archive_file.path, &staging, &entry_name, Some(0o755))
    } else {
        archive::extract_tar_gz(&archive_file.path, &staging, spec.strip)
    };
    if let Err(e) = extract {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive_file.path);
        return Err(e);
    }

    // The wrapper directory the archive uses, kept for the failure message: a
    // renamed entry point is a "the package layout changed" bug upstream, and
    // saying so is more useful than "file not found".
    let entry_candidates = entry_candidates(spec);
    let found = entry_candidates
        .iter()
        .map(|rel| staging.join(rel))
        .find(|p| p.is_file());
    let Some(entry_path) = found else {
        let listing = listing_of(&staging);
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive_file.path);
        return Err(format!(
            "{} ({}) has no entry point. Looked for {}; the extracted tree contains: {}",
            spec.label,
            plan.asset_name,
            entry_candidates.join(", "),
            if listing.is_empty() {
                "(nothing)".to_string()
            } else {
                listing.join(", ")
            }
        ));
    };
    let entry_rel = entry_path
        .strip_prefix(&staging)
        .unwrap_or(&entry_path)
        .to_string_lossy()
        .replace('\\', "/");

    // A native program is executed, not interpreted, so it needs the executable
    // bit that a zip's `external_attributes` may or may not carry. Cheap on
    // Windows, load-bearing on Unix.
    if !spec.needs_node {
        let _ = archive::make_executable(&entry_path);
    }

    // Smoke test. The probe runs *exactly* the pair that will be published and
    // spawned, built once here. That is deliberate: a server probed as
    // `node entry.js` but published as something else is a bug this makes
    // impossible, and it is the only way "it passed the smoke test" can honestly
    // mean "it starts".
    //
    // `--version` is not an option — pyright's server exits non-zero with
    // `Error: Connection input stream is not set` unless it is given `--stdio`,
    // and the native path has no interpreter to hand a flag to. So the probe is a
    // real `initialize` over stdio with a deadline, which is the only check that
    // distinguishes a working server from a file that merely exists.
    let staged_command = command_for(spec, runtime, &entry_path);
    if let Err(e) = smoke_test(&staged_command) {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive_file.path);
        return Err(e);
    }

    publish_dir(&staging, &final_dir)?;
    let _ = std::fs::remove_file(&archive_file.path);

    store::write_record(
        &final_dir,
        &InstallRecord {
            version: plan.version.clone(),
            sha256: archive_file.sha256.clone(),
            entry: entry_rel.clone(),
            asset: plan.asset_name.clone(),
            installed_at: store::now_epoch(),
        },
    )?;

    // The same pair again, now with the published location. The staging directory
    // no longer exists after the rename, so this cannot be the probed pair — and
    // it is rebuilt rather than reused, or the manifest would point at a path that
    // was swept. `command_for` is the same function that built the probed pair, so
    // the only thing that differs is where the entry lives.
    let (program, args) = command_for(spec, runtime, &final_dir.join(&entry_rel));
    Ok(ServerBinary {
        language: spec.id.to_string(),
        version: plan.version.clone(),
        program,
        args,
        managed: true,
    })
}

/// The spawnable pair for a given entry location: `(program, args)`.
///
/// The one place the Node/native distinction lives. A Node-hosted server is
/// `node <entry> <spec args>`; a native one is `<entry> <spec args>`, with
/// nothing prepended — the binary is the program, so passing it its own path
/// would be a stray argument, and passing it through `node` would be a category
/// error.
pub fn command_for(
    spec: ServerSpec,
    runtime: Option<&node::NodeRuntime>,
    entry: &Path,
) -> (PathBuf, Vec<String>) {
    let program = match runtime {
        Some(rt) => rt.executable.clone(),
        None => entry.to_path_buf(),
    };
    (program, trailing_command_args(spec, entry.to_path_buf()))
}

/// Arguments for an entry location: the entry point itself for a Node-hosted
/// server, then the spec's own flags. A native server contributes only the
/// flags — its path is the program, not an argument.
fn trailing_command_args(spec: ServerSpec, entry: PathBuf) -> Vec<String> {
    let mut args = Vec::new();
    if spec.needs_node {
        args.push(entry.to_string_lossy().into_owned());
    }
    args.extend(spec.trailing_args());
    args
}

/// Is this a bare `.gz` — a gzipped single file — rather than a `.tar.gz`?
///
/// The distinction has to be made from the name, because both arrive as `.gz`
/// and the two want different code paths. `.tgz` needs no check: it does not end
/// in `.gz`.
pub fn is_bare_gz(asset_name: &str) -> bool {
    let lower = asset_name.to_ascii_lowercase();
    lower.ends_with(".gz") && !lower.ends_with(".tar.gz")
}

/// Where the entry point may live inside the extracted tree. The spec's `entry`
/// is tried first, then the same name under the npm `package/` wrapper, because
/// `strip` is the only thing that decides whether the wrapper is gone and a
/// wrong `strip` should not look like a missing server.
///
/// The `package/` fallback is not offered for a native server: an npm wrapper is
/// an npm concept, and rust-analyzer's zip is known to have its executable at the
/// root. Listing a candidate that cannot exist would only pad the failure message
/// with a path the user might go looking for.
pub fn entry_candidates(spec: ServerSpec) -> Vec<String> {
    let entry = spec.entry_file_name();
    let mut out = vec![entry.clone()];
    if spec.needs_node {
        let wrapped = format!("package/{}", entry);
        if wrapped != out[0] {
            out.push(wrapped);
        }
    }
    out
}

/// A top-level listing, for the "what did we actually get" error message.
fn listing_of(dir: &Path) -> Vec<String> {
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

/// Spawn the server, send a real `initialize`, and require a framed response.
///
/// Takes the exact `(program, args)` pair that will be published rather than a
/// program and an entry point separately, so the thing that is probed and the
/// thing that runs cannot drift apart.
///
/// This is also the reason `lsp-dl-status` can say `Ready` honestly: the process
/// was observed running and speaking the protocol before anything was published.
fn smoke_test(command: &(PathBuf, Vec<String>)) -> Result<(), String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::Stdio;
    use std::sync::mpsc::{channel, RecvTimeoutError};

    let (program, args) = command;
    let pretty = describe_command(command);

    let mut child = crate::proc::hidden_cmd(&program.to_string_lossy())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("launching {}: {}", pretty, e))?;

    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "processId": std::process::id(),
            "rootUri": serde_json::Value::Null,
            "capabilities": {},
        }
    })
    .to_string();

    if let Some(stdin) = child.stdin.as_mut() {
        let _ =
            stdin.write_all(format!("Content-Length: {}\r\n\r\n{}", body.len(), body).as_bytes());
        let _ = stdin.flush();
    }
    // stdin is closed implicitly when the child is killed below, which is what
    // makes a well-behaved server exit at all.
    drop(child.stdin.take());

    // Every read happens on its own thread and is joined only after the child is
    // dead. Two reasons, both learned the hard way:
    //
    //  * A working language server holds stderr open for the life of the
    //    process, so joining a stderr reader *before* killing it deadlocks.
    //  * A pipe read has no timeout, so a server that prints nothing blocks past
    //    the deadline no matter how carefully the loop checks the clock. The
    //    decision therefore has to come from a channel with `recv_timeout`, not
    //    from a clock check around a blocking read.
    let (tx, rx) = channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break; // the caller gave up
                }
            }
        });
    }
    // stderr is collected the same way: drained on a thread so a chatty failure
    // cannot fill the pipe buffer and wedge the process, joined only after the
    // kill. A bounded read, because a server that chats forever must not make
    // the error message 12 seconds of log.
    let (stderr_tx, stderr_rx) = channel::<Vec<u8>>();
    let stderr_thread = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut chunk = Vec::new();
            let mut reader = BufReader::new(stderr).take(64 * 1024);
            let _ = reader.read_to_end(&mut chunk);
            let _ = stderr_tx.send(chunk);
        })
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    let mut saw_response = false;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                // Any framed response proves the server is speaking LSP. The
                // `initialize` reply is the first thing it writes, and a server
                // that only logs still emits `window/logMessage` frames.
                if line.starts_with("Content-Length:") {
                    saw_response = true;
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => break,
            // The reader thread ended: EOF or a broken pipe, i.e. the process
            // exited. Nothing more can arrive.
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    // Kill first, join second. Any other order can block forever.
    let _ = child.kill();
    let _ = child.wait();
    if let Some(handle) = stderr_thread {
        let _ = handle.join();
    }
    // Whatever the drain thread managed to send, bounded, is all the error
    // message ever needs.
    let stderr_buf = stderr_rx.try_recv().unwrap_or_default();

    if saw_response {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&stderr_buf);
        // Six lines, not three: a Node module-resolution failure prints the
        // `loader:1423` frame, then `throw err;`, then a caret, and only then
        // `Error: Cannot find module …`. A three-line tail cuts off the actual
        // reason, which is the one line worth showing. A *native* server's stderr
        // is just as quotable — it is where a bad image format or a missing
        // shared library lands — so the same tail serves both shapes.
        let tail: Vec<&str> = detail
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.chars().all(|c| "^~ ".contains(c)))
            .take(6)
            .collect();
        Err(if tail.is_empty() {
            format!(
                "{} started but never answered `initialize` - it is not a working language server",
                pretty
            )
        } else {
            format!(
                "{} did not answer `initialize`: {}",
                pretty,
                tail.join(" | ")
            )
        })
    }
}

/// `program arg arg` for an error message. The whole command line, because the
/// most common failure of a language server is a *wrong* command line — a missing
/// `--stdio`, an entry point passed twice, a shebang script handed to an
/// interpreter — and quoting only the program hides all of it.
fn describe_command(command: &(PathBuf, Vec<String>)) -> String {
    let mut out = command.0.to_string_lossy().into_owned();
    for arg in &command.1 {
        out.push(' ');
        out.push_str(arg);
    }
    out
}

/// Replace `final_dir` with `staged`, atomically where the platform allows.
fn publish_dir(staged: &Path, final_dir: &Path) -> Result<(), String> {
    if !final_dir.exists() {
        return super::rename_with_retry(staged, final_dir)
            .map_err(|e| format!("publishing {}: {}", final_dir.display(), e));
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
            // Leave a working install behind rather than none.
            let _ = super::rename_with_retry(&backup, final_dir);
            Err(format!("publishing the new install: {}", e))
        }
    }
}

/// Full install against a real provider and the real HTTP stack.
///
/// `runtime` is `None` for a native server. Nothing here resolves a Node runtime
/// for one, and that is intentional: `mod::runtime_for` is the single place that
/// decides whether a runtime is needed at all, and having a second, implicit
/// source of Node installs is how a user ends up with a runtime they never use.
pub fn install(
    spec: ServerSpec,
    runtime: Option<&node::NodeRuntime>,
) -> Result<ServerBinary, String> {
    let provider = GithubProvider::new(spec.repo.0, spec.repo.1);
    let plan = plan_download(&provider, spec)?;
    install_with(
        spec,
        &plan,
        runtime,
        |url, dir, name, expected, deadline| {
            download::download_verified(url, dir, name, expected, deadline)
        },
    )
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
