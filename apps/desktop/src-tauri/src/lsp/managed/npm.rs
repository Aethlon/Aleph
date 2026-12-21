//! A HARU-private npm prefix.
//!
//! `install.rs` installs language servers **globally** (`npm install -g`), which
//! is the right default for a user who wants the server on their PATH and a poor
//! one for an editor: the global prefix is a shared, permission-sensitive place,
//! its contents depend on which of HARU's languages was installed most recently,
//! and - the failure this module exists to fix - nothing writes down *where* the
//! package landed. A user clicked Install for TypeScript, npm succeeded, and the
//! UI kept reporting "not installed" forever, because the only fact available was
//! "a command called `typescript-language-server` may or may not be on PATH" and
//! PATH is the process's, not the freshly spawned installer's.
//!
//! So this module installs into `~/.haru/lsp/npm` and then writes one line into
//! `~/.haru/lsp.json` (`lsp::registry::record_managed_binary`) recording the exact
//! absolute path. That single write is what makes `lsp_resolve_binary` start
//! returning a real `path`, which is what the frontend's `already-resolved`
//! branch keys on to clear a stale "not installed" row.
//!
//! ## The `.cmd` trap
//!
//! `npm install -g --prefix P` puts shims at `P/<bin>`, `P/<bin>.cmd` and
//! `P/<bin>.ps1` (verified on Windows), and the packages themselves at
//! `P/node_modules/<pkg>/`. **The shims are never recorded.**
//! `lsp::start_server_blocking` spawns with `crate::proc::hidden_cmd`, a bare
//! `Command::new`, and `Command::new` does not consult `PATHEXT` - so a
//! `typescript-language-server.cmd` path would fail to spawn even when the file
//! is right there on disk. Instead the record names the absolute `node.exe` as
//! the program and the package's JS entry point as argv[1], the same shape
//! `server::binary_from_tree` already produces for pyright. The `.cmd` is still
//! written by npm; it is simply never the thing HARU executes.
//!
//! ## Where the entry paths came from
//!
//! Every entry below is a `bin` value read out of the package's own
//! `package.json` on the npm registry (`npm view <pkg> bin --json`), then
//! confirmed against a real `npm install -g --prefix` into a throwaway
//! directory. They are not derived from the package name, because in five cases
//! they are not it: `@vue/language-server` installs `vue-language-server`,
//! `svelte-language-server` installs `svelteserver`, and the vscode servers
//! hyphenate where `default_lsp_configs()` does not.

use super::node;
use super::store;
use crate::lsp::registry::{self, ManagedRecord};
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

/// The Node engine `typescript-language-server` declares today.
///
/// Verified from the package registry: 6.1.0 (`engines.node >= 22.22.2`). This
/// is the **fallback** floor; when the private install exists its own
/// `package.json` is read instead, so a future server version's declared floor
/// wins without another HARU release. It is deliberately TypeScript-only — no
/// other language in the table has an engine requirement this high.
pub const TYPESCRIPT_SERVER_MIN_NODE: &str = "22.22.2";

/// One language's npm install, as published.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PrivateNpmSource {
    /// The npm package to install.
    pub package: String,
    /// Path of the JS entry point **inside the package directory**, exactly as
    /// the package's `bin` field spells it (`lib/cli.mjs`, `out/cli.js`,
    /// `bin/server.js`, or an extensionless `bin/<name>`).
    pub entry: String,
    /// Packages installed alongside `package` because the server resolves them
    /// at runtime without declaring them. Not serialised: the frontend never
    /// builds an install line from this, it only asks HARU to install by
    /// language id, and the compiler is an implementation detail of the server.
    #[serde(skip_serializing)]
    pub companions: Vec<String>,
}

/// `(language id, npm package, JS entry path inside the package, companions)`.
///
/// `python` is deliberately absent. It has a *managed* pyright install -
/// `server::PYRIGHT`, a verified archive under `~/.haru/lsp/python/` with its own
/// digest and smoke test - and `resolve_with` consults the `managed` record
/// **before** the managed path. A private record for python would therefore
/// shadow the verified download forever and permanently disable pyright's
/// detached upgrade, which is a worse bug than the one being fixed here.
const SOURCES: &[(&str, &str, &str, &[&str])] = &[
    (
        "typescript",
        "typescript-language-server",
        "lib/cli.mjs",
        // typescript-language-server declares no dependencies and no peer
        // dependencies, but it loads tsserver by name at runtime, so the
        // compiler has to sit in the same `node_modules` tree to resolve.
        //
        // Pin the TypeScript major: npm's `typescript@latest` moved to the 7.x
        // native/Go package, which ships no `lib/tsserver.js`. Installing it
        // beside the server makes every TypeScript start fail with "Could not
        // find a valid TypeScript installation". 5.9.3 is the last 5.x line
        // that still ships the tsserver the language server drives.
        &["typescript@5.9.3"],
    ),
    (
        "javascript",
        "typescript-language-server",
        "lib/cli.mjs",
        &["typescript@5.9.3"],
    ),
    ("sql", "sql-language-server", "npm_bin/cli.js", &[]),
    (
        "json",
        "vscode-langservers-extracted",
        "bin/vscode-json-language-server",
        &[],
    ),
    (
        "html",
        "vscode-langservers-extracted",
        "bin/vscode-html-language-server",
        &[],
    ),
    (
        "css",
        "vscode-langservers-extracted",
        "bin/vscode-css-language-server",
        &[],
    ),
    (
        "eslint",
        "vscode-langservers-extracted",
        "bin/vscode-eslint-language-server",
        &[],
    ),
    (
        "markdown",
        "vscode-langservers-extracted",
        "bin/vscode-markdown-language-server",
        &[],
    ),
    (
        "yaml",
        "yaml-language-server",
        "bin/yaml-language-server",
        &[],
    ),
    // Taplo is deliberately absent. `@taplo/cli` is the formatter only; Taplo's
    // own docs say the language server is not part of the npm build. Installing
    // it privately produced a `taplo` process that exited before `initialize`
    // with no output. TOML now uses a standalone Taplo binary from PATH.
    ("php", "intelephense", "lib/intelephense.js", &[]),
    (
        "vue",
        "@vue/language-server",
        "bin/vue-language-server.js",
        &[],
    ),
    ("svelte", "svelte-language-server", "bin/server.js", &[]),
    ("shellscript", "bash-language-server", "out/cli.js", &[]),
];

/// `~/.haru/lsp/npm` - the private prefix.
///
/// Reuses [`store::lsp_root`] rather than building its own `~/.haru` path, so
/// the managed tree stays one tree and the "everything HARU downloads lives
/// under `~/.haru/lsp`" property in [`store`] keeps holding for npm packages too.
pub fn npm_prefix() -> PathBuf {
    store::lsp_root().join("npm")
}

/// A language's npm install, or `None` when it has none.
pub fn source_for(language_id: &str) -> Option<PrivateNpmSource> {
    SOURCES
        .iter()
        .find(|(id, ..)| *id == language_id)
        .map(|(_, package, entry, companions)| PrivateNpmSource {
            package: (*package).to_string(),
            entry: (*entry).to_string(),
            companions: companions.iter().map(|c| (*c).to_string()).collect(),
        })
}

/// Every language one package serves.
///
/// The private installer writes one `managed` record per *language*, but npm
/// installs one package that can serve several. Leaving the record on the
/// language that happened to trigger the install is what made the sibling
/// language fall back to a global binary that may not exist: the auto-install
/// latch is keyed on the package (so the second language does not try again),
/// while `resolve_for_start` looks the record up by language and finds none.
/// `typescript`/`javascript` and the five `vscode-langservers-extracted`
/// languages are the cases this exists for.
fn languages_for_package(package: &str) -> Vec<&'static str> {
    SOURCES
        .iter()
        .filter(|(_, candidate, ..)| *candidate == package)
        .map(|(id, ..)| *id)
        .collect()
}

/// The package's own directory inside the prefix.
///
/// Verified against a real `npm install -g --prefix`: scoped packages land at
/// `node_modules/@vue/language-server`, not at `node_modules/@vue\language-server`
/// or anything flattened.
pub fn package_dir(package: &str) -> PathBuf {
    npm_prefix()
        .join("node_modules")
        .join(package.replace('/', std::path::MAIN_SEPARATOR_STR))
}

/// The absolute JS entry point to hand to `node`.
pub fn entry_path(source: &PrivateNpmSource) -> PathBuf {
    package_dir(&source.package).join(&source.entry)
}

/// The minimum Node version a TypeScript language server declares.
///
/// Read from the installed **private** server's `engines.node` when it is
/// present, so the check tracks the package that will actually run. Otherwise
/// the pinned fallback from the registry is used. Only `typescript` and
/// `javascript` consult this.
pub fn typescript_server_min_node() -> String {
    let manifest = package_dir("typescript-language-server").join("package.json");
    manifest_engine_min(&manifest).unwrap_or_else(|| TYPESCRIPT_SERVER_MIN_NODE.to_string())
}

/// The engine floor of the TypeScript server a **global/pinned command** would
/// run, resolved from the shim's own package tree.
///
/// A global npm install keeps the manifest at one of three places depending on
/// the prefix layout (Windows `node_modules` beside the shim, a local
/// `node_modules/.bin` shim, or Unix `lib/node_modules`), so all three are
/// tried. Falling back to [`typescript_server_min_node`] is deliberate: an
/// unreadable tree must not lower the requirement below what HARU knows the
/// current server needs.
pub fn typescript_server_min_node_for(program: &str) -> String {
    let resolved = if program.contains('/') || program.contains('\\') || program.contains(':') {
        PathBuf::from(program)
    } else {
        node::which(program).map(PathBuf::from).unwrap_or_default()
    };
    if resolved.as_os_str().is_empty() {
        return TYPESCRIPT_SERVER_MIN_NODE.to_string();
    }
    let is_node = resolved
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case("node"));
    if is_node {
        return typescript_server_min_node();
    }
    manifest_engine_min_for_shim(&resolved)
        .unwrap_or_else(|| TYPESCRIPT_SERVER_MIN_NODE.to_string())
}

/// The floor declared by a package manifest, if it carries one.
fn manifest_engine_min(manifest: &Path) -> Option<String> {
    let text = std::fs::read_to_string(manifest).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let spec = value.pointer("/engines/node")?.as_str()?;
    parse_engine_min(spec)
}

/// The floor of a `typescript-language-server` package found beside a shim.
fn manifest_engine_min_for_shim(shim: &Path) -> Option<String> {
    let dir = shim.parent()?;
    let mut candidates = vec![
        // npm's global prefix: <prefix>/<bin> and <prefix>/node_modules/<pkg>.
        dir.join("node_modules")
            .join("typescript-language-server")
            .join("package.json"),
    ];
    if let Some(parent) = dir.parent() {
        // A local install's shim lives in node_modules/.bin.
        candidates.push(
            parent
                .join("typescript-language-server")
                .join("package.json"),
        );
        // A Unix global install: <prefix>/bin/<bin> and
        // <prefix>/lib/node_modules/<pkg>.
        candidates.push(
            parent
                .join("lib")
                .join("node_modules")
                .join("typescript-language-server")
                .join("package.json"),
        );
    }
    candidates.iter().find_map(|path| manifest_engine_min(path))
}

/// Turn an npm `engines.node` range into its floor.
///
/// Only the form package authors actually write is accepted (`>=22.22.2`,
/// `>22.22.2`, `^22.22.2`, or a bare version, optionally followed by another
/// clause). Anything else returns `None`, which falls back to the pinned
/// registry floor rather than inventing a compatibility claim.
fn parse_engine_min(spec: &str) -> Option<String> {
    let token = spec
        .split_whitespace()
        .find(|part| !part.is_empty() && !part.starts_with("||"))?;
    let token = token.trim_start_matches(['>', '<', '=', '^', '~']);
    let (major, minor, patch) = super::node::parse_version(token)?;
    Some(format!("{major}.{minor}.{patch}"))
}

/// A Node runtime that satisfies the TypeScript server's engine floor.
///
/// A system Node older than the floor is skipped rather than adopted — the
/// pinned managed Node is the fallback, and the caller is told when even that is
/// incompatible.
pub fn ensure_runtime_for_typescript() -> Result<node::NodeRuntime, String> {
    super::ensure_runtime_at_least(&typescript_server_min_node())
}

/// Backfill managed records for languages that share an already-installed
/// package.
///
/// Older builds recorded only the language that triggered a private npm install.
/// The package and every sibling entry are already on disk, so recognizing them
/// is a metadata write, not a download — which is why this is safe under an
/// install opt-out. Returns how many records were added.
pub fn migrate_shared_records(language_id: &str) -> Result<usize, String> {
    let Some(source) = source_for(language_id) else {
        return Ok(0);
    };
    let siblings = languages_for_package(&source.package);
    if siblings.len() < 2 {
        return Ok(0);
    }
    let Some(existing) = siblings.iter().find_map(|id| {
        let record = registry::managed_record(id)?;
        // A record whose runtime is gone is not evidence of an install.
        if let Some(runtime) = record.runtime.as_deref().filter(|r| !r.trim().is_empty()) {
            if !Path::new(runtime).is_file() {
                return None;
            }
        }
        Some(record)
    }) else {
        return Ok(0);
    };
    let mut written = 0;
    for sibling in siblings {
        if registry::managed_record(sibling).is_some() {
            continue;
        }
        let Some(sibling_source) = source_for(sibling) else {
            continue;
        };
        let entry = entry_path(&sibling_source);
        if !entry.is_file() {
            continue;
        }
        registry::record_managed_binary(
            sibling,
            &ManagedRecord {
                binary: entry.to_string_lossy().into_owned(),
                runtime: existing.runtime.clone(),
                args: existing.args.clone(),
            },
        )?;
        written += 1;
    }
    Ok(written)
}

/// Point an existing private TypeScript record at a compatible Node.
///
/// Returns whether anything changed. A record written by an older HARU can name
/// a system Node that is now too old; the package and entry are still valid, so
/// only the `runtime` field is rewritten. Never installs a *server* — the
/// server is already there.
pub fn repair_typescript_runtime(language_id: &str, minimum: &str) -> Result<bool, String> {
    let Some(record) = registry::managed_record(language_id) else {
        return Ok(false);
    };
    if let Some(runtime) = record
        .runtime
        .as_deref()
        .map(str::trim)
        .filter(|runtime| !runtime.is_empty())
    {
        if let Some(version) = super::node::run_version_probe(Path::new(runtime)) {
            if super::node::version_at_least(&version, minimum) {
                return Ok(false);
            }
        }
    }
    let runtime = ensure_runtime_for_typescript()?;
    registry::record_managed_binary(
        language_id,
        &ManagedRecord {
            runtime: Some(runtime.program()),
            ..record
        },
    )?;
    Ok(true)
}

/// The TypeScript installation `typescript-language-server` should drive.
///
/// The server does not bundle TypeScript and does not declare it as a peer; it
/// searches the workspace and then its own `node_modules` for a `typescript`
/// package. A globally installed `typescript-language-server` on a project with
/// no local TypeScript therefore exits during `initialize` with "Could not find
/// a valid TypeScript installation". The workspace copy wins (that is the
/// project's compiler version); HARU's private copy is the fallback.
///
/// The private copy is additionally required to be a **5.x** compiler. It can be
/// filled by something other than the TypeScript install itself:
/// `vscode-langservers-extracted` (the JSON/HTML/CSS/ESLint/Markdown server
/// bundle) declares `typescript: ^4.0.5`, so on a machine where a data file was
/// opened before any `.ts`, the private prefix can hold a 4.9 compiler with a
/// perfectly valid `lib/tsserver.js`. Accepting that would silently violate the
/// pinned compiler invariant and hand the server a TypeScript older than it
/// expects; `ensure_typescript` then installs the pinned 5.9.3 instead. A
/// *workspace* copy is never second-guessed — the project owns that version.
pub fn typescript_lib(workspace: Option<&str>) -> Option<PathBuf> {
    if let Some(root) = workspace.map(str::trim).filter(|r| !r.is_empty()) {
        if let Some(tsserver) =
            readable_tsserver(&Path::new(root).join("node_modules").join("typescript"))
        {
            return Some(tsserver);
        }
    }
    let private = npm_prefix().join("node_modules").join("typescript");
    let tsserver = readable_tsserver(&private)?;
    match installed_major_version(&private) {
        // HARU's own compiler must be the pinned 5.x line. The npm package for
        // TypeScript 7 no longer ships `lib/tsserver.js`, and the bundle's 4.x
        // dependency has none of the 5.x APIs the server was built against.
        Some(major) if major >= 5 => Some(tsserver),
        Some(_) => None,
        // A package.json we cannot read at all is not evidence of a wrong
        // compiler; keep the file that is visibly there rather than forcing a
        // reinstall on a layout we merely do not recognise.
        None => Some(tsserver),
    }
}

/// The `lib/tsserver.js` inside an installed `typescript` package.
fn readable_tsserver(package_dir: &Path) -> Option<PathBuf> {
    let tsserver = package_dir.join("lib").join("tsserver.js");
    tsserver.is_file().then_some(tsserver)
}

/// The major version an installed package reports in its own `package.json`.
///
/// Read rather than inferred from a directory name: `npm install -g --prefix`
/// keeps every compiler at `node_modules/typescript`, whatever version it is,
/// so the only thing that tells 4.9 from 5.9 is the manifest itself.
fn installed_major_version(package_dir: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(package_dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let version = value.get("version")?.as_str()?;
    version.split('.').next()?.parse().ok()
}

/// Make a usable TypeScript compiler available, installing HARU's private copy
/// when neither the workspace nor the private prefix has one.
///
/// `allow_install` is the user's automatic-install policy. With it off a missing
/// compiler is reported, never fetched; an existing workspace/private compiler
/// is still used, so a machine that already has one keeps working.
pub fn ensure_typescript(
    app: &AppHandle,
    workspace: Option<&str>,
    allow_install: bool,
) -> Result<PathBuf, String> {
    if let Some(path) = typescript_lib(workspace) {
        return Ok(path);
    }
    if !allow_install {
        return Err(
            "no TypeScript compiler was found, and automatic installation is off. Install \
             typescript@5.9.3 or enable automatic installs."
                .to_string(),
        );
    }
    install_language(app, "typescript")?;
    typescript_lib(None).ok_or_else(|| {
        "typescript-language-server was installed, but its TypeScript package has no \
         lib/tsserver.js — the package layout changed upstream"
            .to_string()
    })
}

/// The npm executable that belongs to the Node runtime in use.
///
/// A managed Node distribution ships npm in the same directory as `node.exe`
/// (`npm.cmd` on Windows, `npm` elsewhere). Resolving it from the runtime is
/// what makes a download-only machine self-sufficient: `npm` on PATH would be
/// absent even though the runtime HARU just installed contains it.
fn npm_program(runtime: &node::NodeRuntime) -> String {
    if let Some(dir) = runtime.executable.parent() {
        for name in ["npm.cmd", "npm.exe", "npm"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    node::which("npm").unwrap_or_else(|| "npm".to_string())
}

/// Install one language's packages into the private prefix and record the result.
///
/// Returns the absolute path of the JS entry point, which is what the frontend
/// shows the user after a successful install.
///
/// The write into `lsp.json` is the point of the whole function. Without it the
/// package is on disk and HARU has no idea it exists, which is precisely the
/// state the user was left in: an install that succeeded and a UI that never
/// noticed.
pub fn install_language(app: &AppHandle, language_id: &str) -> Result<String, String> {
    let source = source_for(language_id).ok_or_else(|| {
        format!(
            "'{}' has no private npm package - HARU installs it from {} or not at all",
            language_id,
            crate::lsp::install::builtin_recipes()
                .into_iter()
                .find(|r| r.id == language_id)
                .map(|r| r.manager)
                .unwrap_or_else(|| "any package manager".to_string())
        )
    })?;

    // Private npm installs are allowed to fetch HARU's own Node. The old path
    // required a system Node/npm and failed on exactly the clean Windows
    // machine the managed runtime exists for.
    //
    // TypeScript is the one language whose server declares a Node floor
    // (`engines.node >= 22.22.2` in 6.1.0), so it may not adopt an older system
    // Node. The floor used for the *install* is the registry pin rather than the
    // currently installed manifest: the package npm is about to fetch is newer,
    // and an old 5.x server's lower floor must not select a runtime the new one
    // refuses. Every other language keeps the existing "any modern Node" rule.
    let is_typescript = matches!(language_id, "typescript" | "javascript");
    let mut runtime = if is_typescript {
        super::ensure_runtime_at_least(TYPESCRIPT_SERVER_MIN_NODE)?
    } else {
        super::ensure_runtime()?
    };
    let npm = npm_program(&runtime);

    store::with_install_lock(|| install_packages(app, language_id, &source, &npm))?;

    let entry = entry_path(&source);
    if !entry.is_file() {
        return Err(format!(
            "{} installed but {} is missing (package top level: {}) - the package's \
             `bin` layout changed upstream",
            source.package,
            entry.display(),
            listing(&package_dir(&source.package))
        ));
    }

    // The package that just landed may declare a newer floor than the one known
    // before the install (for example an upgrade from an older server). Read its
    // own manifest now and repair the runtime before it is recorded, so the
    // record never points at a Node the installed server refuses. This is outside
    // the install lock because installing Node takes the same lock.
    if is_typescript {
        let declared = typescript_server_min_node();
        if !runtime.satisfies(&declared) {
            runtime = super::ensure_runtime_at_least(&declared)?;
        }
    }
    let runtime_path = runtime.program();

    // Every language this package serves, not only the one that asked. The
    // package is physically installed once, but each language has its own
    // entry point inside it (`vscode-json-language-server` is not
    // `vscode-css-language-server`), so the record has to be built per
    // language. Without the matching records the sibling languages resolve to
    // nothing and the shared auto-install latch keeps them from ever
    // retrying; with the wrong entry they would run another language's
    // server. See `languages_for_package`.
    store::with_install_lock(|| -> Result<(), String> {
        for language in languages_for_package(&source.package) {
            let Some(sibling) = source_for(language) else {
                continue;
            };
            let sibling_entry = entry_path(&sibling);
            if !sibling_entry.is_file() {
                // The bundle should ship every one of its servers. A layout
                // change that removed one must not be recorded as spawnable.
                tracing::warn!(
                    "lsp managed: {} installed without {}; not recording '{}'",
                    source.package,
                    sibling_entry.display(),
                    language
                );
                continue;
            }
            registry::record_managed_binary(
                language,
                &ManagedRecord {
                    // The entry point is argv[1], never the program: see the
                    // `.cmd` trap in this module's header.
                    binary: sibling_entry.to_string_lossy().into_owned(),
                    runtime: Some(runtime_path.clone()),
                    // No `args`: leaving them unset means the language's shipped
                    // config supplies them, so `sql`'s `up --method stdio` and
                    // `shellscript`'s `start` stay correct without a reinstall.
                    args: None,
                },
            )?;
        }
        Ok(())
    })?;
    Ok(entry.to_string_lossy().into_owned())
}

/// Run `npm install -g --prefix <prefix> <packages...>`, streaming the output to
/// the same `lsp-install-progress` event the global installer uses.
fn install_packages(
    app: &AppHandle,
    language_id: &str,
    source: &PrivateNpmSource,
    npm: &str,
) -> Result<(), String> {
    let prefix = npm_prefix();
    std::fs::create_dir_all(&prefix)
        .map_err(|e| format!("creating {}: {}", prefix.display(), e))?;

    let mut argv: Vec<String> = vec![
        npm.into(),
        "install".into(),
        "-g".into(),
        "--prefix".into(),
        prefix.to_string_lossy().into_owned(),
        source.package.clone(),
    ];
    argv.extend(source.companions.iter().cloned());

    let summary = format!(
        "Installing {} into {} (via npm)",
        source.package,
        prefix.display()
    );
    crate::lsp::install::emit_progress(app, language_id, "start", &summary);
    let mut log: Vec<String> = vec![format!("$ {}", argv.join(" "))];
    // Same 600s ceiling as the managed downloads: this is the "nothing is
    // cached, block" path, where the alternative is a language server that never
    // appears at all.
    crate::lsp::install::run_step(
        app,
        language_id,
        &argv,
        Some(super::COLD_INSTALL_BUDGET),
        &mut log,
    )
    .map_err(|e| {
        let tail = log.join("\n");
        crate::lsp::install::emit_progress(app, language_id, "error", &e);
        format!("{}\n{}", e, tail)
    })?;

    let msg = format!("installed {} into {}", source.package, prefix.display());
    crate::lsp::install::emit_progress(app, language_id, "done", &msg);
    Ok(())
}

/// A short top-level listing, for the "the layout changed" error. An error that
/// names what *is* there is what makes that diagnosable without a terminal.
fn listing(dir: &Path) -> String {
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
    if names.is_empty() {
        "(empty)".to_string()
    } else {
        names.join(", ")
    }
}

/// Install a language's server into the private prefix and return the absolute
/// path of the JS entry point it will be launched through.
///
/// Returns the *entry* path, not the `node` path, because that is the file whose
/// existence proves the install worked - `node` exists on any machine that got
/// this far.
#[tauri::command]
pub async fn lsp_install_private(app: AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || install_language(&app, &id))
        .await
        .map_err(|e| format!("lsp_install_private join failed: {}", e))?
}

#[cfg(test)]
#[path = "npm_tests.rs"]
mod tests;
