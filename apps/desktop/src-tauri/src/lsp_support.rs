//! Language-server support metadata: the languages `default_lsp_configs()` does
//! not ship, plus the install/prerequisite facts the UI needs to explain a
//! server that is not there.
//!
//! Two commands, deliberately separate:
//!
//! * `lsp_extra_configs` — additional `LspServerConfig`s. `default_lsp_configs()`
//!   is the shipped set; this returns the entries that were missing from it, so
//!   the frontend registry can register them next to the builtins.
//! * `lsp_support_manifest` — everything the frontend needs to *explain* a
//!   language: which server would serve it, the exact command that installs it,
//!   which binaries must already exist for that command to work, and which LSP
//!   capabilities the server actually advertises.
//!
//! The manifest is the answer to the "0 servers" dead-end. A missing server is
//! not a failure - it is a missing install, and the install command is data.
//! Without it the UI can only say "unavailable", which reads as breakage.

use serde::Serialize;
use std::collections::HashSet;

use crate::lsp::LspServerConfig;

/// A binary that must already be on PATH for the install command (or the
/// server itself) to work. The frontend turns this into a one-shot notification
/// rather than letting the user watch a spawn fail with no explanation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prerequisite {
    /// The binary name, probed with `where`/`which` on the user's machine.
    pub binary: String,
    /// Plain sentence naming the prerequisite and where to get it.
    pub detail: String,
    /// True when the *install* cannot proceed without it.
    ///
    /// The distinction is the whole point. `go` blocks `go install gopls@latest`
    /// outright, so a missing Go is a dead end the user must clear first and
    /// deserves its own notification. `node` does not block anything: npm
    /// already refuses to run without it, and the install line already names it.
    /// Reporting both as "could not install X because Y was not found" would
    /// claim HARU tried something it never attempted.
    pub blocking: bool,
}

/// What a language's server advertises, as the frontend's `LspCapabilities`.
///
/// Declared rather than discovered because the declaration has to exist before
/// the server is running: a capability marked false is never offered as a menu
/// item or registered as a Monaco provider, so the editor cannot pretend to
/// offer rename from a server that has none.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub completion: bool,
    pub hover: bool,
    pub definition: bool,
    pub references: bool,
    pub document_symbol: bool,
    pub code_action: bool,
    pub diagnostics: bool,
    pub formatting: bool,
    pub rename: bool,
    pub signature_help: bool,
}

impl Capabilities {
    /// The answer for a server that has not started: nothing is claimed. The
    /// frontend's equivalent is an absent `LspCapabilities` (every field
    /// optional), so "unknown" is expressed the same way on both sides.
    #[cfg(test)]
    const fn none() -> Self {
        Self {
            completion: false,
            hover: false,
            definition: false,
            references: false,
            document_symbol: false,
            code_action: false,
            diagnostics: false,
            formatting: false,
            rename: false,
            signature_help: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageSupport {
    pub language_id: String,
    /// Human label for the UI ("PHP", "Shell scripts").
    pub label: String,
    pub file_extensions: Vec<String>,
    /// The command + args HARU spawns. Empty when the language has no server
    /// config at all (which is itself a reportable state).
    pub command: String,
    pub args: Vec<String>,
    /// `["npm", "install", "-g", "intelephense"]` — copy-pasteable as-is.
    pub install_command: Vec<String>,
    /// The binary the install command is expected to put on PATH.
    pub install_binary: String,
    /// True when HARU can run the install itself (a `lsp_install_server`
    /// recipe exists); false when the user has to do it by hand.
    pub auto_installable: bool,
    /// How HARU can install this language **into its own npm prefix**, or `None`
    /// when it cannot.
    ///
    /// This is the capability that fixes the "Install succeeded, the UI still
    /// says not installed" bug: the global installer only ever leaves a package
    /// somewhere on PATH, which tells the frontend nothing it can act on. A
    /// private install writes the resolved absolute path into `~/.haru/lsp.json`,
    /// so `lsp_resolve_binary` starts returning a real `path` and the row clears.
    /// Derived from `lsp::managed::npm::source_for` rather than declared here, so
    /// the manifest can never promise a private install the backend cannot run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_npm: Option<crate::lsp::managed::npm::PrivateNpmSource>,
    pub prerequisites: Vec<Prerequisite>,
    pub capabilities: Capabilities,
    /// A caveat the user needs: a deprecated invocation, a heavier alternative,
    /// a formatter that is not a language server.
    pub notes: Option<String>,
    /// True when the entry comes from `default_lsp_configs()`.
    pub builtin: bool,
}

fn cfg(
    name: &str,
    language_id: &str,
    command: &str,
    args: &[&str],
    exts: &[&str],
) -> LspServerConfig {
    LspServerConfig {
        name: name.into(),
        language_id: language_id.into(),
        command: command.into(),
        args: args.iter().map(|a| (*a).into()).collect(),
        file_extensions: exts.iter().map(|e| (*e).into()).collect(),
        initialization_options: None,
        enabled: true,
        root_uri: None,
    }
}

/// The languages `default_lsp_configs()` was missing.
///
/// Every entry is a *server*, not a linter: each one speaks LSP over stdio and
/// answers `textDocument/*`. Where a toolchain is a hard prerequisite it is
/// declared in the manifest below rather than hidden behind a spawn failure.
pub fn extra_lsp_configs() -> Vec<LspServerConfig> {
    vec![
        cfg(
            "PHP",
            "php",
            "intelephense",
            &["--stdio"],
            &["php", "phtml"],
        ),
        // `solargraph stdio` — solargraph takes the transport as a positional
        // subcommand, not as a `--stdio` flag. `solargraph` with no argument
        // opens a TCP socket, which a stdio client cannot talk to.
        cfg(
            "Ruby",
            "ruby",
            "solargraph",
            &["stdio"],
            &["rb", "rake", "gemspec"],
        ),
        cfg("Vue", "vue", "vue-language-server", &["--stdio"], &["vue"]),
        cfg(
            "Svelte",
            "svelte",
            "svelteserver",
            &["--stdio"],
            &["svelte"],
        ),
        // `bash-language-server start` — the `start` subcommand selects stdio.
        cfg(
            "Shell scripts",
            "shellscript",
            "bash-language-server",
            &["start"],
            &["sh", "bash", "zsh", "ksh"],
        ),
    ]
}

const RUST_INSTALL: [&str; 4] = ["rustup", "component", "add", "rust-analyzer"];
const GO_INSTALL: [&str; 3] = ["go", "install", "golang.org/x/tools/gopls@latest"];

fn npm(pkg: &str) -> Vec<String> {
    vec!["npm".into(), "install".into(), "-g".into(), pkg.into()]
}

/// One manifest row for a language whose install command HARU can run itself
/// (`lsp_install_server` has a matching recipe). Everything else builds its row
/// inline, because its `auto_installable` is `false`.
///
/// Derived from `lsp::install`'s recipe table rather than kept as a literal
/// list: the two drifted, and the drift produced an install button that always
/// failed for `php`, `ruby`, `vue`, `svelte` and `shellscript`.
fn auto_installable(language_id: &str) -> bool {
    crate::lsp::install::has_install_recipe(language_id)
}

fn prereq(binary: &str, detail: &str, blocking: bool) -> Prerequisite {
    Prerequisite {
        binary: binary.into(),
        detail: detail.into(),
        blocking,
    }
}

/// Blocks: `go install golang.org/x/tools/gopls@latest` cannot run without Go.
fn go_prereq() -> Prerequisite {
    prereq(
        "go",
        "the Go toolchain must be installed first - gopls is built from Go source (https://go.dev/dl/)",
        true,
    )
}

/// Does NOT block: HARU installs rust-analyzer as a **standalone managed
/// binary** (see `lsp::managed::server::RUST_ANALYZER`), so completion, hovers,
/// go-to-definition, rename and diagnostics all work with no Rust toolchain
/// present. A toolchain is needed to *build* a Rust project, which is the
/// harness's concern rather than the language server's.
///
/// This was `blocking: true`, which made HARU tell users to install several
/// hundred megabytes of Rust before features that need none of it — and, when
/// `rustup` was already installed but the component was not, to install a
/// toolchain they already had. The text below is the truth; the probe decides
/// whether it is worth mentioning at all.
fn rust_prereq() -> Prerequisite {
    prereq(
        "cargo",
        "only needed to build Rust projects, not to run rust-analyzer - HARU installs a standalone managed copy under ~/.haru/lsp/ and needs no toolchain",
        false,
    )
}

/// Blocks: eclipse.jdt.ls is a Java application and needs a JVM to launch.
fn jdk_prereq() -> Prerequisite {
    prereq(
        "java",
        "eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH first",
        true,
    )
}

/// Does NOT block: npm reports a missing Node itself, and every install line
/// already begins with `npm`. Reporting it as "could not install X because node
/// was not found" would claim HARU attempted an install it never made.
fn node_prereq() -> Prerequisite {
    prereq(
        "node",
        "this server is a Node.js program - install Node.js 20 or newer first (https://nodejs.org)",
        false,
    )
}

/// Blocks: `gem install solargraph` needs Ruby, and Ruby is also the language
/// being analysed - a missing Ruby is unfixable either way.
fn ruby_prereq() -> Prerequisite {
    prereq(
        "ruby",
        "solargraph is a gem - Ruby must be installed first (https://ruby-lang.org)",
        true,
    )
}

/// The full explanation table: every language HARU knows about, whether or not
/// its server is installed.
///
/// A row exists for each `default_lsp_configs()` language *and* each entry of
/// `extra_lsp_configs()`, so "which server would serve this file, and how do I
/// get it" always has an answer.
///
/// **Exactly one row per language id.** The two tables are merged by a bare
/// `rows.push`, so nothing but [`dedupe_by_language`] stops a language from
/// being claimed twice, and a second row for a language is invisible to the
/// frontend: the lookup tables are keyed on `languageId`, so the extra row is
/// either a silent overwrite or a second entry in a surface that lists servers.
pub fn language_support_manifest() -> Vec<LanguageSupport> {
    let mut rows: Vec<LanguageSupport> = crate::lsp::default_lsp_configs()
        .iter()
        .map(|c| {
            let (install_binary, install_command, prerequisites, notes, auto) = match c
                .language_id
                .as_str()
            {
                "typescript" | "javascript" => (
                    "typescript-language-server",
                    vec![
                        "npm".into(),
                        "install".into(),
                        "-g".into(),
                        "typescript@5.9.3".into(),
                        "typescript-language-server".into(),
                    ],
                    vec![node_prereq()],
                    Some(
                        "typescript-language-server drives tsserver itself, but it does not \
                             bundle TypeScript. HARU pins typescript@5.9.3 because the 7.x npm \
                             package no longer ships lib/tsserver.js."
                            .into(),
                    ),
                    true,
                ),
                "python" => (
                    "pyright-langserver",
                    npm("pyright"),
                    vec![node_prereq()],
                    Some(
                        "pyright ships as an npm package and needs only Node.js, not a Python \
                             virtualenv. For linting, install ruff separately - ruff is a linter \
                             and formatter, not a language server."
                            .into(),
                    ),
                    true,
                ),
                "rust" => (
                    "rust-analyzer",
                    RUST_INSTALL.iter().map(|s| (*s).into()).collect(),
                    vec![rust_prereq()],
                    Some(
                        "HARU downloads rust-analyzer as a standalone managed binary, so no \
                             Rust toolchain is required. `rustup component add rust-analyzer` is \
                             kept as a one-click fallback for when that download is unavailable; \
                             it does need rustup on PATH."
                            .into(),
                    ),
                    true,
                ),
                "go" => (
                    "gopls",
                    GO_INSTALL.iter().map(|s| (*s).into()).collect(),
                    vec![go_prereq()],
                    None,
                    true,
                ),
                "java" => (
                    "jdtls",
                    vec![],
                    vec![jdk_prereq()],
                    Some(
                        "eclipse.jdt.ls has no package-manager install; download a release and \
                             put its bin/ on PATH."
                            .into(),
                    ),
                    false,
                ),
                "c" | "cpp" => (
                    "clangd",
                    vec![],
                    vec![prereq(
                        "clangd",
                        "clangd ships with LLVM - Windows: winget install LLVM.LLVM, macOS: brew \
                             install llvm, Debian/Ubuntu: apt install clangd",
                        false,
                    )],
                    Some(
                        "clangd analyses a real compilation database, so a C/C++ toolchain and \
                             compile_commands.json are what make it useful."
                            .into(),
                    ),
                    false,
                ),
                "php" => (
                    "intelephense",
                    npm("intelephense"),
                    vec![node_prereq()],
                    None,
                    true,
                ),
                "ruby" => (
                    "solargraph",
                    vec!["gem".into(), "install".into(), "solargraph".into()],
                    vec![ruby_prereq()],
                    Some(
                        "Shopify's ruby-lsp is the newer server, but it composes its own gem \
                             bundle and needs Ruby 3+; solargraph is the lower-friction default."
                            .into(),
                    ),
                    true,
                ),
                "vue" => (
                    "vue-language-server",
                    npm("@vue/language-server"),
                    vec![node_prereq()],
                    None,
                    true,
                ),
                "svelte" => (
                    "svelteserver",
                    npm("svelte-language-server"),
                    vec![node_prereq()],
                    Some(
                        "the npm package is svelte-language-server but the executable it \
                             installs is svelteserver."
                            .into(),
                    ),
                    true,
                ),
                "shellscript" => (
                    "bash-language-server",
                    npm("bash-language-server"),
                    vec![node_prereq()],
                    Some(
                        "shellcheck and shfmt are optional but recommended - without shellcheck \
                             there are no lint diagnostics."
                            .into(),
                    ),
                    true,
                ),
                "powershell" => (
                    "pwsh",
                    vec![],
                    vec![prereq(
                        "pwsh",
                        "needs PowerShell 7 plus the PowerShellEditorServices module",
                        true,
                    )],
                    Some(
                        "the PowerShell language server is a PowerShell module: it runs inside \
                             pwsh, so PowerShell 7 (https://aka.ms/powershell) and \
                             PowerShellEditorServices are both required. The VS Code PowerShell \
                             extension (ms-vscode.PowerShell) vendors the module."
                            .into(),
                    ),
                    false,
                ),
                // The `vscode-langservers-extracted` family. One package
                // publishes all five binaries, so that is the install line
                // for every one of them - and `lsp::install`'s recipe table
                // already runs exactly that command, so the copy-paste line
                // and the one-click button do the same thing.
                //
                // The names below were each checked against the npm registry,
                // not copied from a blog post, and the results are not what
                // the command names suggest:
                //   vscode-json-language-server       exists (v1.3.4), bin matches.
                //   vscode-markdown-language-server   exists (v0.5.0) but publishes NO bin.
                //   vscode-html-language-server       does not exist (404).
                //   vscode-css-language-server        resolves but has no dist-tag/bin.
                //   vscode-eslint-language-server    does not exist (404).
                // vscode-langservers-extracted (v4.10.0) is the only publisher,
                // and it names its binaries `vscode-*-language-server` - with a
                // hyphen where `default_lsp_configs()` has none. So the install
                // succeeds and the command HARU spawns may still not be on PATH.
                // That is a defect in `default_lsp_configs`, which this file
                // only describes; it is named in each note instead of being
                // papered over with a package that does not exist.
                "json" => (
                    "vscode-json-language-server",
                    npm("vscode-langservers-extracted"),
                    vec![node_prereq()],
                    Some(
                        "vscode-json-language-server validates, completes, hovers and formats \
                             JSON; it has no symbol tree, no references and no cross-file \
                             definition, so those stay unavailable. The \
                             vscode-langservers-extracted package installs the same server as \
                             vscode-json-language-server (hyphenated), which is not the command \
                             HARU spawns."
                            .into(),
                    ),
                    true,
                ),
                "yaml" => (
                    "yaml-language-server",
                    npm("yaml-language-server"),
                    vec![node_prereq()],
                    Some(
                        "the npm package and the executable it installs are both \
                             yaml-language-server. The server is schema-aware when a JSON schema \
                             is reachable, so completion improves in a project that declares one."
                            .into(),
                    ),
                    true,
                ),
                "toml" => (
                    "taplo",
                    Vec::new(),
                    Vec::new(),
                    Some(
                        "Taplo's language server is not part of the npm build. Install the \
                             standalone `taplo` binary from \
                             https://github.com/tamasfe/taplo/releases and put it on PATH; HARU \
                             runs it as `taplo lsp stdio`."
                            .into(),
                    ),
                    false,
                ),
                "markdown" => (
                    "vscode-markdown-language-server",
                    npm("vscode-langservers-extracted"),
                    vec![node_prereq()],
                    Some(
                        "vscode-langservers-extracted installs this server as \
                             vscode-markdown-language-server; the command HARU spawns is \
                             vscode-markdown-language-server, so on some installs the binary is \
                             present under a different name than the one HARU looks for."
                            .into(),
                    ),
                    true,
                ),
                "html" => (
                    "vscode-html-language-server",
                    npm("vscode-langservers-extracted"),
                    vec![node_prereq()],
                    Some(
                        "no package named vscode-html-language-server exists on npm; \
                             vscode-langservers-extracted is what publishes this server, as \
                             vscode-html-language-server. The same naming caveat as the Markdown \
                             server applies."
                            .into(),
                    ),
                    true,
                ),
                "css" => (
                    "vscode-css-language-server",
                    npm("vscode-langservers-extracted"),
                    vec![node_prereq()],
                    Some(
                        "one server covers .css, .scss and .less. It ships as \
                             vscode-css-language-server inside vscode-langservers-extracted; \
                             there is no usable vscode-css-language-server package of its own."
                            .into(),
                    ),
                    true,
                ),
                "eslint" => (
                    "vscode-eslint-language-server",
                    npm("vscode-langservers-extracted"),
                    vec![node_prereq()],
                    Some(
                        "this server analyses ESLint configuration files, not JavaScript - \
                             plain .js and .ts are served by typescript-language-server. It needs \
                             eslint and the plugins a project declares to be resolvable from that \
                             project."
                            .into(),
                    ),
                    true,
                ),
                // Verified on npm: `sql-language-server` (v1.7.1) is a real
                // Microsoft package whose bin is the command `default_lsp_configs`
                // spawns, and `lsp::install` already installs it with npm. So this
                // one is auto-installable, unlike csharp/dart/kotlin below.
                "sql" => (
                    "sql-language-server",
                    npm("sql-language-server"),
                    vec![node_prereq()],
                    Some(
                        "Microsoft publishes sql-language-server as an npm package, so it \
                             installs from npm like the other JavaScript-delivered servers. It \
                             analyses SQL text only - HARU does not connect it to a live database, \
                             so there is no schema-aware completion until the project provides \
                             one."
                            .into(),
                    ),
                    true,
                ),

                // -- Servers that are their own language's toolchain ----------
                //
                // `auto_installable: false` and no prerequisites, because there
                // is no prerequisite to name: the server IS the toolchain.
                // Reporting `dart` or `OmniSharp` as a prerequisite would be
                // listing the server as its own blocker, and the copy belongs
                // in `notes` where it is read once.
                "csharp" => (
                    "OmniSharp",
                    vec![],
                    Vec::new(),
                    Some(
                        "OmniSharp is a released binary, not a package - download \
                             omnisharp-win-x64 / omnisharp-linux-x64 / omnisharp-osx from \
                             https://github.com/OmniSharp/omnisharp-roslyn/releases and put \
                             OmniSharp on PATH. It needs the .NET SDK, or msbuild on Windows, to \
                             load a project."
                            .into(),
                    ),
                    false,
                ),
                "dart" => (
                    "dart",
                    vec![],
                    Vec::new(),
                    Some(
                        "the Dart SDK IS the language server - there is nothing separate to \
                             install, and `dart language-server` is a subcommand of the SDK \
                             binary. Get the SDK from https://dart.dev/get-dart (or install \
                             Flutter, which bundles it). Analysis needs a package_config.json, so \
                             it works on a project, not on a loose file."
                            .into(),
                    ),
                    false,
                ),
                "kotlin" => (
                    "kotlin-language-server",
                    vec![],
                    Vec::new(),
                    Some(
                        "download the kotlin-language-server release from \
                             https://github.com/fwcd/kotlin-language-server/releases and put the \
                             binary on PATH. It is a self-contained launcher and needs a JDK, but \
                             it is not a package-manager install, so HARU cannot offer a button \
                             for it."
                            .into(),
                    ),
                    false,
                ),

                // Anything `default_lsp_configs()` grows from here on. A row with
                // no install command is a row nobody can act on, so it says
                // plainly that it has none instead of implying a registry is
                // about to be extended.
                _ => (
                    c.command.as_str(),
                    vec![],
                    Vec::new(),
                    Some(
                        "HARU ships no install for this server - see its own documentation \
                             for how to obtain it, then put it on PATH."
                            .into(),
                    ),
                    false,
                ),
            };

            // Servers that are pure "does this file parse" checks report a
            // deliberately small capability set: they colour and validate, and
            // nothing else. Offering rename from them would be a dead menu item.
            let capabilities = match c.language_id.as_str() {
                "json" | "html" | "css" | "markdown" | "yaml" => Capabilities {
                    completion: true,
                    hover: true,
                    definition: false,
                    references: false,
                    document_symbol: false,
                    code_action: false,
                    diagnostics: true,
                    formatting: true,
                    rename: false,
                    signature_help: false,
                },
                "c" | "cpp" => Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: false,
                    code_action: false,
                    diagnostics: true,
                    formatting: true,
                    rename: true,
                    signature_help: true,
                },
                _ => Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: true,
                    code_action: true,
                    diagnostics: true,
                    formatting: true,
                    rename: true,
                    signature_help: true,
                },
            };

            LanguageSupport {
                language_id: c.language_id.clone(),
                label: c.name.clone(),
                file_extensions: c.file_extensions.clone(),
                command: c.command.clone(),
                args: c.args.clone(),
                install_command,
                install_binary: install_binary.to_string(),
                auto_installable: auto || auto_installable(c.language_id.as_str()),
                private_npm: crate::lsp::managed::npm::source_for(&c.language_id),
                prerequisites,
                capabilities,
                notes,
                builtin: true,
            }
        })
        .collect();

    for extra in extra_lsp_configs() {
        let (caps, notes, prerequisites) = match extra.language_id.as_str() {
            "php" => (
                Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: true,
                    code_action: false,
                    diagnostics: true,
                    formatting: true,
                    rename: false,
                    signature_help: false,
                },
                Some(
                    "intelephense does not implement textDocument/rename or signature help — \
                     those actions stay unavailable for PHP rather than failing silently."
                        .into(),
                ),
                vec![node_prereq()],
            ),
            "ruby" => (
                Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: true,
                    code_action: false,
                    diagnostics: true,
                    formatting: true,
                    rename: false,
                    signature_help: true,
                },
                Some(
                    "solargraph's rename is still marked experimental upstream, so it is reported \
                     as unsupported."
                        .into(),
                ),
                vec![ruby_prereq()],
            ),
            "shellscript" => (
                Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: true,
                    code_action: true,
                    // Only with shellcheck on PATH; declared false so the UI
                    // never promises diagnostics this server may not produce.
                    diagnostics: false,
                    formatting: false,
                    rename: true,
                    signature_help: false,
                },
                Some(
                    "diagnostics come from shellcheck and formatting from shfmt - install those \
                     two next to the language server to get them."
                        .into(),
                ),
                vec![node_prereq()],
            ),
            _ => (
                Capabilities {
                    completion: true,
                    hover: true,
                    definition: true,
                    references: true,
                    document_symbol: true,
                    code_action: true,
                    diagnostics: true,
                    formatting: true,
                    rename: true,
                    signature_help: true,
                },
                None,
                vec![node_prereq()],
            ),
        };

        rows.push(LanguageSupport {
            language_id: extra.language_id.clone(),
            label: extra.name.clone(),
            file_extensions: extra.file_extensions.clone(),
            command: extra.command.clone(),
            args: extra.args.clone(),
            install_command: match extra.language_id.as_str() {
                "php" => npm("intelephense"),
                "ruby" => vec!["gem".into(), "install".into(), "solargraph".into()],
                "vue" => npm("@vue/language-server"),
                "svelte" => npm("svelte-language-server"),
                "shellscript" => npm("bash-language-server"),
                _ => Vec::new(),
            },
            install_binary: extra.command.clone(),
            // Derived, like the arm above. This was a hardcoded `true`, so these
            // five languages drew a working Install button while the recipe table
            // had nothing to run for them - and the only answer the user could
            // get was "No install recipe for '<id>'."
            auto_installable: auto_installable(extra.language_id.as_str()),
            private_npm: crate::lsp::managed::npm::source_for(&extra.language_id),
            prerequisites,
            capabilities: caps,
            notes,
            builtin: false,
        });
    }

    dedupe_by_language(rows)
}

/// Collapse the merged table to one row per language id, keeping the first.
///
/// First wins, and the first is always the `default_lsp_configs()` row when a
/// language is claimed by both tables: the shipped set is the one whose config
/// the editor actually spawns, and its arm is the one carrying the install
/// facts. An `extra_lsp_configs()` entry for an already-shipped language is a
/// mistake in that table, and this says so by leaving it out rather than
/// printing two explanations that disagree.
///
/// A no-op on today's tables — the two are disjoint, which is what
/// `extensions_are_unique_across_every_server` also implies — and the guard
/// against the next language that is added to both.
fn dedupe_by_language(rows: Vec<LanguageSupport>) -> Vec<LanguageSupport> {
    let mut seen: HashSet<String> = HashSet::with_capacity(rows.len());
    rows.into_iter()
        .filter(|row| seen.insert(row.language_id.clone()))
        .collect()
}

#[tauri::command]
pub fn lsp_extra_configs() -> Vec<LspServerConfig> {
    extra_lsp_configs()
}

#[tauri::command]
pub fn lsp_support_manifest() -> Vec<LanguageSupport> {
    language_support_manifest()
}

#[cfg(test)]
mod tests {
    use super::{
        dedupe_by_language, extra_lsp_configs, language_support_manifest, Capabilities,
        LanguageSupport,
    };
    use crate::lsp::default_lsp_configs;
    use std::collections::{HashMap, HashSet};

    /// The guard itself, exercised on a duplicate that cannot exist today.
    ///
    /// `manifest_has_exactly_one_row_per_language` passes on the shipped tables
    /// for the boring reason that they are disjoint, so it says nothing about
    /// whether the dedup works. This feeds it a language claimed twice and
    /// asserts the two rules that matter: the count drops, and the survivor is
    /// the *first* row - the shipped `default_lsp_configs()` one, which is the
    /// config the editor actually spawns.
    #[test]
    fn dedupe_keeps_one_row_and_keeps_the_first() {
        let rows = language_support_manifest();
        let yaml = rows
            .iter()
            .find(|r| r.language_id == "yaml")
            .cloned()
            .expect("a yaml row");
        let mut shadow = yaml.clone();
        shadow.label = "YAML (the extra table's row)".into();
        shadow.builtin = false;

        let merged = dedupe_by_language(vec![yaml.clone(), shadow.clone()]);
        assert_eq!(merged.len(), 1, "the duplicate row must be dropped");
        assert_eq!(merged[0].label, yaml.label);
        assert!(
            merged[0].builtin,
            "the shipped config is the one that must win"
        );

        // Order is otherwise preserved, and a non-duplicate passes through
        // untouched rather than being re-ordered or filtered.
        let json = rows
            .iter()
            .find(|r| r.language_id == "json")
            .cloned()
            .expect("a json row");
        let both = dedupe_by_language(vec![yaml, json.clone(), shadow]);
        assert_eq!(both.len(), 2);
        assert_eq!(both[1].language_id, json.language_id);
    }

    /// The dead-end this table exists to close: every language HARU can spawn
    /// must have a row that says how to get it.
    #[test]
    fn manifest_covers_every_builtin_language() {
        let covered: HashSet<String> = language_support_manifest()
            .into_iter()
            .map(|r| r.language_id)
            .collect();
        for c in default_lsp_configs() {
            assert!(
                covered.contains(&c.language_id),
                "no manifest row for builtin language '{}'",
                c.language_id
            );
        }
    }

    /// **One row per language id, and no row for a language that does not
    /// exist.** The manifest is a table keyed on `languageId`, so a second row
    /// for a language is not a second explanation the user can choose between —
    /// it is a duplicate every "list the servers" surface prints and the header
    /// count then over-reports.
    ///
    /// The two halves are asserted together because they fail apart: the two
    /// config tables are merged by a bare `push`, so a language added to
    /// `default_lsp_configs()` while it is still in `extra_lsp_configs()`
    /// (or the reverse) is a duplicate row, and a dedup that dropped rows
    /// instead of keeping the first would quietly lose a language.
    #[test]
    fn manifest_has_exactly_one_row_per_language() {
        let rows = language_support_manifest();
        let mut seen: HashSet<String> = HashSet::with_capacity(rows.len());
        for row in &rows {
            assert!(
                seen.insert(row.language_id.clone()),
                "language '{}' has {} manifest rows - the frontend keys on languageId, so \
                 the extra row is a duplicate it cannot tell apart",
                row.language_id,
                rows.iter()
                    .filter(|r| r.language_id == row.language_id)
                    .count()
            );
        }

        let mut expected: HashSet<String> = default_lsp_configs()
            .iter()
            .map(|c| c.language_id.clone())
            .collect();
        expected.extend(extra_lsp_configs().into_iter().map(|c| c.language_id));
        assert_eq!(
            seen, expected,
            "the manifest must cover every language in default_lsp_configs() + \
             extra_lsp_configs() exactly once"
        );
    }

    /// The three languages a real report showed twice, pinned by name.
    ///
    /// They are the multi-extension builtin servers — `.yaml`/`.yml`,
    /// `.json`/`.jsonc`, `.md`/`.mdx` — so anything that keys a *server list* on
    /// file extensions rather than on the language produces two indistinguishable
    /// rows for each, and a count that reads 7 when 4 languages are involved.
    /// Asserted on the manifest because that is where the row count is decided.
    #[test]
    fn the_multi_extension_data_servers_appear_once() {
        let rows = language_support_manifest();
        for id in ["yaml", "json", "markdown"] {
            let matching: Vec<&LanguageSupport> =
                rows.iter().filter(|r| r.language_id == id).collect();
            assert_eq!(
                matching.len(),
                1,
                "'{}' has {} manifest rows",
                id,
                matching.len()
            );
            // And it is a genuinely multi-extension language, so the invariant
            // above is doing real work rather than passing on a single-extension
            // language that could never have duplicated.
            assert!(
                matching[0].file_extensions.len() > 1,
                "'{}' claims one extension, so this test proves nothing about it",
                id
            );
        }
    }

    #[test]
    fn manifest_covers_every_extra_language() {
        let covered: HashSet<String> = language_support_manifest()
            .into_iter()
            .map(|r| r.language_id)
            .collect();
        for c in extra_lsp_configs() {
            assert!(
                covered.contains(&c.language_id),
                "no row for '{}'",
                c.language_id
            );
        }
    }

    /// A duplicate extension would make which server serves a file depend on
    /// registration order - the class of bug that reads as "sometimes broken".
    #[test]
    fn extensions_are_unique_across_every_server() {
        let mut seen: HashSet<String> = HashSet::new();
        let mut rows = default_lsp_configs();
        rows.extend(extra_lsp_configs());
        for c in &rows {
            for ext in &c.file_extensions {
                assert!(
                    seen.insert(ext.clone()),
                    "extension '.{}' is claimed by more than one server",
                    ext
                );
            }
        }
    }

    /// A row with no install command cannot be acted on, which is the same as
    /// no row at all.
    #[test]
    fn every_auto_installable_row_has_an_install_command_and_binary() {
        for row in language_support_manifest() {
            if !row.auto_installable {
                continue;
            }
            assert!(
                !row.install_command.is_empty(),
                "'{}' claims auto-install but has no command",
                row.language_id
            );
            assert!(
                !row.install_binary.trim().is_empty(),
                "'{}' has no binary to probe after install",
                row.language_id
            );
        }
    }

    /// The distinction the one-shot notification hangs on: a *blocking*
    /// prerequisite is one the install command genuinely cannot proceed without,
    /// so it earns its own notification. Node is not one - npm already refuses to
    /// run without it, and every affected install line begins with `npm`. Marking
    /// it blocking would produce "Could not install the Python language server,
    /// because node was not found" for a case HARU never attempted.
    #[test]
    fn blocking_prerequisites_are_exactly_the_toolchain_the_install_needs() {
        let rows: HashMap<String, LanguageSupport> = language_support_manifest()
            .into_iter()
            .map(|r| (r.language_id.clone(), r))
            .collect();

        let blocking = |id: &str| -> Vec<String> {
            rows.get(id)
                .map(|r| {
                    r.prerequisites
                        .iter()
                        .filter(|p| p.blocking)
                        .map(|p| p.binary.clone())
                        .collect()
                })
                .unwrap_or_default()
        };

        assert_eq!(blocking("go"), vec!["go"]);
        // Cargo does NOT block rust-analyzer. HARU installs rust-analyzer as a
        // standalone managed binary, so completion and diagnostics work with no
        // Rust toolchain at all; the toolchain is only needed to *build*. This
        // asserted `vec!["cargo"]` while `rust_prereq()` was non-blocking, and
        // the disagreement is what made HARU tell users to install several
        // hundred megabytes of Rust for features that need none of it.
        assert!(
            blocking("rust").is_empty(),
            "a managed standalone server must not be gated on a toolchain"
        );
        assert_eq!(blocking("java"), vec!["java"]);
        assert_eq!(blocking("ruby"), vec!["ruby"]);
        // npm / gem delivered servers are never blocked by the runtime they run on.
        assert!(blocking("python").is_empty(), "node must not block pyright");
        assert!(
            blocking("typescript").is_empty(),
            "node must not block tsserver"
        );
        assert!(
            blocking("php").is_empty(),
            "node must not block intelephense"
        );
        assert!(blocking("vue").is_empty());
        assert!(blocking("svelte").is_empty());
        assert!(blocking("shellscript").is_empty());
        // clangd's prerequisite is clangd itself - an install, not a toolchain.
        assert!(blocking("c").is_empty());
        assert!(blocking("cpp").is_empty());
    }

    /// Every language the user can open must name the server that would serve
    /// it - including the ones whose server is only a manual download, whose
    /// `install_command` is empty by design.
    #[test]
    fn every_row_names_a_server_binary_and_extensions() {
        for row in language_support_manifest() {
            assert!(
                !row.command.trim().is_empty(),
                "'{}' has no server command",
                row.language_id
            );
            assert!(
                !row.file_extensions.is_empty(),
                "'{}' claims no file extension",
                row.language_id
            );
        }
    }

    /// Self-consistency, so an install command cannot quietly stop producing the
    /// binary the row claims to install: for the npm-shaped commands (the only
    /// ones HARU auto-installs) the package name is the last argument.
    ///
    /// This does not compare against `lsp::install`'s recipe table - that is a
    /// private fn in another module - so it catches a bad edit here, not a
    /// divergence between the two tables.
    #[test]
    fn npm_install_commands_name_the_binary_they_install() {
        /// Rows where the last argument is not a superstring of the binary. Each
        /// one is a naming fact about the package, not a licence to guess:
        ///   python  - the `pyright` package installs `pyright-langserver`.
        ///   ruby    - `gem install solargraph` installs `solargraph`.
        ///   vue     - the `@vue/language-server` package installs `vue-language-server`.
        ///   svelte  - the `svelte-language-server` package installs `svelteserver`.
        const NAMED_PACKAGES: [&str; 4] = ["python", "ruby", "vue", "svelte"];
        /// Rows installed by the bundle package, which publishes several servers
        /// and hyphenates their names. See the `_ =>` arm's comment for the
        /// registry evidence.
        const BUNDLED_PACKAGES: [&str; 5] = ["json", "html", "css", "eslint", "markdown"];
        for row in language_support_manifest() {
            if !row.auto_installable || row.install_command.is_empty() {
                continue;
            }
            let Some(last) = row.install_command.last() else {
                continue;
            };
            let pkg = last.trim_start_matches('@');
            assert!(
                pkg.contains(&row.install_binary)
                    || NAMED_PACKAGES.contains(&row.language_id.as_str())
                    || BUNDLED_PACKAGES.contains(&row.language_id.as_str()),
                "'{}' installs '{}' but claims to produce '{}'",
                row.language_id,
                last,
                row.install_binary
            );
        }
    }

    /// The defect this whole table fell into, pinned.
    ///
    /// `LanguageSupport` is `#[serde(rename_all = "camelCase")]`, so the command
    /// emits `languageId` / `fileExtensions` / `installCommand` / `installBinary`
    /// / `autoInstallable` and never the snake_case spellings. A row read with the
    /// wrong casing loses its id, is dropped, and the manifest quietly stops
    /// being the answer to anything — which is exactly how a project with
    /// `vscode-json-language-server` configured was told HARU had no
    /// configuration for `.json` files.
    ///
    /// The frontend half of this is `apps/desktop/src/lib/lsp/support.ts`; the
    /// assertion here is on the wire shape that half has to match.
    #[test]
    fn manifest_serializes_camel_case_so_the_frontend_can_read_it() {
        let rows = language_support_manifest();
        let json = serde_json::to_value(
            rows.iter()
                .find(|r| r.language_id == "json")
                .expect("json row"),
        )
        .expect("serializable");
        for camel in [
            "languageId",
            "fileExtensions",
            "installCommand",
            "installBinary",
            "autoInstallable",
        ] {
            assert!(
                json.get(camel).is_some(),
                "the json row has no '{}' field - the frontend reads camelCase",
                camel
            );
        }
        // The nested capability keys are camelCase too, which is why the
        // top-level fields have to be: it is one convention on the wire.
        let caps = json.get("capabilities").expect("capabilities");
        for camel in ["documentSymbol", "codeAction", "signatureHelp"] {
            assert!(caps.get(camel).is_some(), "capabilities has no '{}'", camel);
        }
    }

    /// The empty `_ =>` arm returned no install command at all, which made these
    /// ten languages un-clickable in the manifest *and* left them with no notes:
    /// the row existed, and said nothing actionable. Each now has a real command
    /// (npm-distributable ones) or a truthful reason it has none.
    #[test]
    fn the_npm_distributable_data_servers_are_actionable() {
        let rows: HashMap<String, LanguageSupport> = language_support_manifest()
            .into_iter()
            .map(|r| (r.language_id.clone(), r))
            .collect();
        for id in ["json", "yaml", "markdown", "html", "css", "eslint", "sql"] {
            let row = rows
                .get(id)
                .unwrap_or_else(|| panic!("no row for '{}'", id));
            assert!(row.auto_installable, "'{}' is npm-installable", id);
            assert!(
                row.install_command.starts_with(&[
                    "npm".to_string(),
                    "install".to_string(),
                    "-g".to_string()
                ]),
                "'{}' does not install from npm: {:?}",
                id,
                row.install_command
            );
            assert!(
                !row.install_binary.trim().is_empty(),
                "'{}' names no binary",
                id
            );
            assert!(row.notes.is_some(), "'{}' carries no caveat to read", id);
            // Node is a prerequisite for every one of them, and never a blocking
            // one: npm refuses to run without it and the line already says npm.
            assert!(
                row.prerequisites
                    .iter()
                    .any(|p| p.binary == "node" && !p.blocking),
                "'{}' does not declare node as an advisory prerequisite",
                id
            );
        }
    }

    /// The three whose server is the language's own toolchain. Claiming an npm
    /// package for them would be a plausible-but-wrong install line, so each gets
    /// no command, `auto_installable: false`, and a note that says where it
    /// actually comes from.
    #[test]
    fn the_toolchain_servers_are_not_claimed_to_be_npm_installable() {
        let rows: HashMap<String, LanguageSupport> = language_support_manifest()
            .into_iter()
            .map(|r| (r.language_id.clone(), r))
            .collect();
        for id in ["csharp", "dart", "kotlin"] {
            let row = rows
                .get(id)
                .unwrap_or_else(|| panic!("no row for '{}'", id));
            assert!(!row.auto_installable, "'{}' is not an npm install", id);
            assert!(
                row.install_command.is_empty(),
                "'{}' claims an install command it does not have",
                id
            );
            let notes = row.notes.as_deref().unwrap_or_default();
            assert!(
                !notes.is_empty(),
                "'{}' gives no reason there is no install",
                id
            );
            assert!(
                !row.prerequisites.iter().any(|p| p.blocking),
                "'{}' must not list its own server as a blocking prerequisite",
                id
            );
        }
        // Dart and Kotlin are their own toolchain, and the note says so in those
        // words rather than pointing at a package.
        assert!(rows["dart"]
            .notes
            .as_deref()
            .unwrap_or_default()
            .contains("SDK IS the language server"));
        assert!(rows["kotlin"]
            .notes
            .as_deref()
            .unwrap_or_default()
            .contains("releases"));
    }

    /// Every `default_lsp_configs()` extension reaches a manifest row, and every
    /// row is reachable *by* an extension - the invariant whose absence let a
    /// `.json` file be reported as a registry gap.
    #[test]
    fn every_configured_extension_resolves_to_a_row() {
        let rows = language_support_manifest();
        for c in default_lsp_configs() {
            let row = rows
                .iter()
                .find(|r| r.language_id == c.language_id)
                .unwrap_or_else(|| panic!("no manifest row for '{}'", c.language_id));
            for ext in &c.file_extensions {
                assert!(
                    row.file_extensions.contains(ext),
                    "'{}' claims .{} but its row lists {:?}",
                    c.language_id,
                    ext,
                    row.file_extensions
                );
            }
        }
    }

    /// The one-shot notification is keyed on the binary, so a prerequisite with
    /// no probe name could never be checked.
    #[test]
    fn prerequisites_are_probeable_binaries() {
        for row in language_support_manifest() {
            for p in row.prerequisites {
                assert!(
                    !p.binary.trim().is_empty(),
                    "'{}' has an unnamed prerequisite",
                    row.language_id
                );
                assert!(
                    p.binary
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric()
                            || matches!(c, '.' | '_' | '-' | '\\' | '/')),
                    "prerequisite '{}' is not a bare binary name",
                    p.binary
                );
            }
        }
    }

    #[test]
    fn the_never_started_capability_set_is_all_false() {
        let none = Capabilities::none();
        for (name, on) in [
            ("completion", none.completion),
            ("hover", none.hover),
            ("definition", none.definition),
            ("references", none.references),
            ("documentSymbol", none.document_symbol),
            ("codeAction", none.code_action),
            ("diagnostics", none.diagnostics),
            ("formatting", none.formatting),
            ("rename", none.rename),
            ("signatureHelp", none.signature_help),
        ] {
            assert!(!on, "'{}' must default to unsupported", name);
        }
    }

    /// A declared-but-absent capability must not be silently re-enabled by a
    /// later refactor that blanket-assigns `Capabilities { x: true, .. }`.
    #[test]
    fn known_capability_ceilings_are_declared() {
        let rows = language_support_manifest();
        let php = rows
            .iter()
            .find(|r| r.language_id == "php")
            .expect("php row");
        assert!(!php.capabilities.rename, "intelephense has no rename");
        let json = rows
            .iter()
            .find(|r| r.language_id == "json")
            .expect("json row");
        assert!(
            !json.capabilities.references,
            "vscode-json has no references"
        );
        assert!(json.capabilities.formatting, "vscode-json does format");
        let sh = rows
            .iter()
            .find(|r| r.language_id == "shellscript")
            .expect("shell row");
        assert!(
            !sh.capabilities.diagnostics,
            "bash-language-server diagnostics need shellcheck, which is not guaranteed"
        );
        assert!(!Capabilities::none().completion);
    }
}
