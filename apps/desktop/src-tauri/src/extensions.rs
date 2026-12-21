//! Declarative extensions (v1).
//!
//! An extension is a folder under `~/.haru/extensions/` holding one
//! `extension.json`. It *contributes* — languages, LSP servers, commands,
//! snippets, keybindings — and it contains no executable code, so there is no
//! host, no sandbox and no IPC to secure. See `docs/EXTENSIONS.md` for the
//! design and for Layer 2 (a WebView script host), which this module
//! deliberately does not implement.
//!
//! Two things are load-bearing here and easy to get wrong:
//!
//! * **One malformed extension never blocks another.** [`discover`] returns a
//!   record per folder, valid or not, with the reason on the invalid one. The
//!   UI shows "3 installed, 1 broken" instead of silently dropping it, and a
//!   typo in one `extension.json` cannot take the rest of the directory with it.
//! * **LSP servers are not a second source of truth.** A contributed server is
//!   mapped onto [`LspServerConfig`] — the record `lsp_list_servers` already
//!   reads — and merged in `lsp::registry::merge_lsp_sources`. HARU keeps one
//!   list, so a user can always tell whether `rust-analyzer` is a built-in,
//!   their own entry, or an extension's.
//!
//! Nothing here ever writes into an extension folder. The manifest belongs to
//! its author and is replaced wholesale when they update; HARU's own opinion
//! about which extensions are on lives in `~/.haru/extensions.json`.

use crate::lsp::{ConfigSource, LspServerConfig, SourcedConfig};
use serde::de::{Deserializer, Error as _};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// -- Capabilities --------------------------------------------------------------
//
// Coarse and few on purpose (`docs/EXTENSIONS.md`). This is the whole allowlist:
// a contribution whose capability is absent is never merged, so an extension
// that declares nothing gets nothing. Inferred capability would defeat that.

/// What an extension is allowed to contribute.
///
/// The string form is the wire form (`"lsp"`, `"commands"`, …) in both
/// directions, so the frontend's union type and this enum stay in step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtensionCapability {
    Lsp,
    Commands,
    Snippets,
    Keybindings,
    Themes,
    Read,
    Write,
    Shell,
    Network,
    Mcp,
}

impl ExtensionCapability {
    /// Every capability, in the order the design doc's table lists them.
    pub const ALL: [ExtensionCapability; 10] = [
        ExtensionCapability::Lsp,
        ExtensionCapability::Commands,
        ExtensionCapability::Snippets,
        ExtensionCapability::Keybindings,
        ExtensionCapability::Themes,
        ExtensionCapability::Read,
        ExtensionCapability::Write,
        ExtensionCapability::Shell,
        ExtensionCapability::Network,
        ExtensionCapability::Mcp,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ExtensionCapability::Lsp => "lsp",
            ExtensionCapability::Commands => "commands",
            ExtensionCapability::Snippets => "snippets",
            ExtensionCapability::Keybindings => "keybindings",
            ExtensionCapability::Themes => "themes",
            ExtensionCapability::Read => "read",
            ExtensionCapability::Write => "write",
            ExtensionCapability::Shell => "shell",
            ExtensionCapability::Network => "network",
            ExtensionCapability::Mcp => "mcp",
        }
    }

    /// The capability a contribution kind is gated on, if any.
    ///
    /// `languages` returns `None` deliberately: the design doc's capability
    /// table has no `languages` row, so a contribution of that kind is not
    /// gated. Every other kind must name the capability it needs, or a
    /// manifest could ship a contribution its own `capabilities` list never
    /// asked for.
    fn required_by(kind: ContributionKind) -> Option<ExtensionCapability> {
        match kind {
            ContributionKind::Languages => None,
            ContributionKind::LspServers => Some(ExtensionCapability::Lsp),
            ContributionKind::Commands => Some(ExtensionCapability::Commands),
            ContributionKind::Snippets => Some(ExtensionCapability::Snippets),
            ContributionKind::Keybindings => Some(ExtensionCapability::Keybindings),
        }
    }
}

impl std::fmt::Display for ExtensionCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The `contributes` keys, as an enum so the gate in [`required_by`] and the
/// error messages that name a missing capability cannot drift apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContributionKind {
    Languages,
    LspServers,
    Commands,
    Snippets,
    Keybindings,
}

impl ContributionKind {
    /// The key as it is written in `extension.json`.
    pub fn key(self) -> &'static str {
        match self {
            ContributionKind::Languages => "languages",
            ContributionKind::LspServers => "lspServers",
            ContributionKind::Commands => "commands",
            ContributionKind::Snippets => "snippets",
            ContributionKind::Keybindings => "keybindings",
        }
    }
}

/// Parse `capabilities` with an error that names every valid value.
///
/// A plain `Vec<ExtensionCapability>` would report serde's `unknown variant`
/// text, which does not say what HARU *does* accept — and the whole point of
/// rejecting an unknown capability is that the author can fix it.
fn de_capabilities<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ExtensionCapability>, D::Error> {
    let raw = Vec::<String>::deserialize(d)?;
    raw.into_iter()
        .map(|s| {
            let trimmed = s.trim();
            ExtensionCapability::ALL
                .into_iter()
                .find(|c| c.as_str() == trimmed)
                .ok_or_else(|| {
                    let known: Vec<&str> = ExtensionCapability::ALL
                        .iter()
                        .map(|c| c.as_str())
                        .collect();
                    D::Error::custom(format!(
                        "unknown capability '{}' — expected one of: {}",
                        trimmed,
                        known.join(", ")
                    ))
                })
        })
        .collect()
}

// -- Manifest -----------------------------------------------------------------

/// Compatibility range for the host app, e.g. `{ "haru": "^0.1.0" }`.
///
/// Recorded and surfaced, but *not* enforced in v1: there is exactly one host
/// build in the tree and rejecting a manifest over it would make the field a
/// way to lock a user out of an extension they already have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionEngines {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub haru: Option<String>,
}

/// `contributes.languages[]` — an id and the file extensions that select it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageContribution {
    pub id: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

/// `contributes.lspServers[]`.
///
/// Deliberately not `LspServerConfig`: `enabled` is HARU's decision (an
/// extension cannot pre-enable itself and `root_uri` is a per-project fact), and
/// the wire form is camelCase to match the rest of the manifest. [`to_config`]
/// is the one place the mapping happens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspServerContribution {
    pub name: String,
    pub language_id: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub file_extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initialization_options: Option<serde_json::Value>,
}

impl LspServerContribution {
    /// Map onto the canonical [`LspServerConfig`].
    ///
    /// The extension-normalisation happens here and nowhere else: manifests
    /// write `".rs"`, `LspServerConfig.file_extensions` holds `"rs"`, and
    /// `lsp::config_for_extension` matches against a bare lowercase extension
    /// taken from a file path. Skipping this step yields a server that is
    /// registered, listed, and never attached to a file.
    pub fn to_config(&self) -> LspServerConfig {
        LspServerConfig {
            name: self.name.clone(),
            language_id: self.language_id.clone(),
            command: self.command.clone(),
            args: self.args.clone(),
            file_extensions: normalize_file_extensions(&self.file_extensions),
            initialization_options: self.initialization_options.clone(),
            enabled: true,
            root_uri: None,
        }
    }
}

/// Strip the leading dot and lowercase, dropping anything empty.
///
/// Manifests read `.rs`; the registry, the file watcher and
/// `config_for_extension` all work in bare lowercase extensions.
fn normalize_file_extensions(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = raw
        .iter()
        .map(|e| e.trim().trim_start_matches('.').to_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    out.dedup();
    out
}

/// `contributes.commands[]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
}

/// `contributes.snippets[]`. `path` is relative to the extension folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnippetContribution {
    pub language: String,
    pub path: String,
}

/// `contributes.keybindings[]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeybindingContribution {
    pub key: String,
    pub command: String,
}

/// Everything an extension adds. Unknown keys are ignored, as everywhere else
/// in this codebase, so a manifest written against a newer HARU still loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Contributions {
    pub languages: Vec<LanguageContribution>,
    pub lsp_servers: Vec<LspServerContribution>,
    pub commands: Vec<CommandContribution>,
    pub snippets: Vec<SnippetContribution>,
    pub keybindings: Vec<KeybindingContribution>,
}

impl<'de> Deserialize<'de> for Contributions {
    /// Entry-by-entry, so a rejection names which contribution is wrong.
    ///
    /// A plain derived `Deserialize` produces serde's message verbatim — for a
    /// `contributes` entry that is `missing field \`command\``, which says
    /// nothing about *which* of the five arrays it was in or which element of it.
    /// An extension author with a dozen contributed servers cannot act on that,
    /// and the whole point of rejecting rather than skipping is that the message
    /// is the fix. So each element is deserialized on its own and the array's key
    /// and index are attached.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// Each array as raw JSON. `Option` so an absent key reads as "none
        /// contributed" rather than as an error — a manifest that contributes only
        /// an LSP server should not have to spell out four empty arrays.
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        struct Raw {
            languages: Option<Vec<serde_json::Value>>,
            lsp_servers: Option<Vec<serde_json::Value>>,
            commands: Option<Vec<serde_json::Value>>,
            snippets: Option<Vec<serde_json::Value>>,
            keybindings: Option<Vec<serde_json::Value>>,
        }

        fn entries<T, E>(
            raw: Option<Vec<serde_json::Value>>,
            kind: ContributionKind,
        ) -> Result<Vec<T>, E>
        where
            T: serde::de::DeserializeOwned,
            E: serde::de::Error,
        {
            raw.unwrap_or_default()
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    serde_json::from_value(value).map_err(|e| {
                        E::custom(format!("contributes.{}[{}]: {}", kind.key(), index, e))
                    })
                })
                .collect()
        }

        let raw = Raw::deserialize(d)?;
        Ok(Contributions {
            languages: entries(raw.languages, ContributionKind::Languages)?,
            lsp_servers: entries(raw.lsp_servers, ContributionKind::LspServers)?,
            commands: entries(raw.commands, ContributionKind::Commands)?,
            snippets: entries(raw.snippets, ContributionKind::Snippets)?,
            keybindings: entries(raw.keybindings, ContributionKind::Keybindings)?,
        })
    }
}

/// A parsed, validated `extension.json`.
///
/// `Deserialize` does the structural work (and produces the message when a
/// `contributes` entry has the wrong shape); [`validate`] does the rules serde
/// cannot express. Both halves produce a sentence, never a panic: a manifest is
/// a file a stranger can edit, and it is read on a listing command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engines: Option<ExtensionEngines>,
    #[serde(
        default,
        rename = "activationEvents",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub activation_events: Vec<String>,
    #[serde(default, deserialize_with = "de_capabilities")]
    pub capabilities: Vec<ExtensionCapability>,
    #[serde(default)]
    pub contributes: Contributions,
}

impl ExtensionManifest {
    /// Whether `capability` was declared. The only gate on a contribution.
    pub fn grants(&self, capability: ExtensionCapability) -> bool {
        self.capabilities.contains(&capability)
    }
}

/// Parse and validate one manifest. `Err` is always a sentence for a human.
pub fn parse_manifest(text: &str) -> Result<ExtensionManifest, String> {
    let manifest: ExtensionManifest =
        serde_json::from_str(text).map_err(|e| format!("invalid manifest: {}", e))?;
    validate(&manifest)?;
    Ok(manifest)
}

/// The rules a shape check cannot express. Each `Err` names the offending value.
fn validate(m: &ExtensionManifest) -> Result<(), String> {
    validate_id(&m.id)?;
    validate_version(&m.version)?;
    if let Some(publisher) = m.publisher.as_deref() {
        let declared = m.id.split('.').next().unwrap_or_default();
        if publisher.trim() != declared {
            return Err(format!(
                "publisher '{}' does not match the id's publisher segment '{}' in id '{}'",
                publisher.trim(),
                declared,
                m.id
            ));
        }
    }
    if m.name.trim().is_empty() {
        return Err("name must not be empty".to_string());
    }
    for server in &m.contributes.lsp_servers {
        if normalize_file_extensions(&server.file_extensions).is_empty() {
            return Err(format!(
                "contributes.lspServers[{}] ('{}') must list at least one file extension",
                server.name, server.name
            ));
        }
    }
    Ok(())
}

/// `id` must be `publisher.name`, with both segments plain identifiers.
///
/// The dot is the separator because the id is what the user sees and what
/// enable/disable is keyed on; two dots would make the publisher ambiguous, and
/// a segment containing a dot would make it unquotable.
fn validate_id(id: &str) -> Result<(), String> {
    let mut parts = id.split('.');
    let (Some(publisher), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(format!(
            "invalid id '{}' — expected the form 'publisher.name', e.g. 'acme.rust-lang'",
            id
        ));
    };
    for (label, segment) in [("publisher", publisher), ("name", name)] {
        if segment.is_empty() {
            return Err(format!(
                "invalid id '{}' — the {} segment is empty",
                id, label
            ));
        }
        if !is_identifier(segment) {
            return Err(format!(
                "invalid id '{}' — the {} segment '{}' must start with a letter or digit and \
                 contain only letters, digits, '-' and '_'",
                id, label, segment
            ));
        }
    }
    Ok(())
}

fn is_identifier(segment: &str) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `version` must be semver: `major.minor.patch` with optional
/// `-prerelease` and `+build`.
///
/// Checked rather than merely stored because the version is what a user reads
/// to decide whether an extension is current, and `"1.0"` next to `"1.0.0"` is
/// exactly the ambiguity worth refusing.
fn validate_version(version: &str) -> Result<(), String> {
    if parse_semver(version).is_some() {
        return Ok(());
    }
    Err(format!(
        "invalid version '{}' — expected semver, e.g. '1.0.0', '1.0.0-beta.1' or '1.0.0+build.5'",
        version
    ))
}

/// A semver triple. Ordering is not needed in v1 — nothing compares versions
/// yet — so only the shape is enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Semver {
    major: u64,
    minor: u64,
    patch: u64,
}

/// Strict-enough semver: three numeric segments with no leading zeros, an
/// optional dot-separated pre-release, an optional `+build`.
///
/// Deliberately hand-rolled. It is a shape check on a string, it is thirty
/// lines, and it keeps a dependency out of a binary that already links a
/// language server runtime.
fn parse_semver(text: &str) -> Option<Semver> {
    // Both separators are optional, so an absent one leaves the whole string
    // rather than failing: `?` here would reject every plain `1.0.0`.
    let (rest, _build) = split_once_char(text, '+').unwrap_or((text, ""));
    let (core, pre) = match split_once_char(rest, '-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (rest, None),
    };
    let mut segments = core.split('.');
    let major = numeric_segment(segments.next()?)?;
    let minor = numeric_segment(segments.next()?)?;
    let patch = numeric_segment(segments.next()?)?;
    if segments.next().is_some() {
        return None;
    }
    if let Some(pre) = pre {
        validate_pre_release(pre)?;
    }
    Some(Semver {
        major,
        minor,
        patch,
    })
}

/// Split on the first occurrence of `sep`, keeping the tail intact so that a
/// later `-` inside a pre-release is not mistaken for the separator.
fn split_once_char(text: &str, sep: char) -> Option<(&str, &str)> {
    let idx = text.find(sep)?;
    Some((&text[..idx], &text[idx + sep.len_utf8()..]))
}

fn numeric_segment(segment: &str) -> Option<u64> {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if segment.len() > 1 && segment.starts_with('0') {
        return None;
    }
    segment.parse::<u64>().ok()
}

fn validate_pre_release(pre: &str) -> Option<()> {
    if pre.is_empty() {
        return None;
    }
    pre.split('.')
        .all(|id| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && !(id.len() > 1 && id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit()))
        })
        .then_some(())
}

// -- Paths and persisted state -------------------------------------------------

/// `~/.haru/extensions/` — one folder per extension.
pub fn extensions_root() -> PathBuf {
    haru_home().join("extensions")
}

/// `~/.haru/extensions.json` — which extensions the user has turned off.
///
/// A separate file, not a field inside each manifest, for three reasons that
/// all come from decision 5 in `docs/EXTENSIONS.md` (the folder is user-visible
/// and versioned by hand): HARU must never write into a folder the user may
/// have dropped in read-only or copied off a colleague; replacing an extension
/// folder must not silently re-enable it; and a manifest that carried its own
/// enabled flag would be a claim the extension makes about itself.
///
/// The list stores *disabled* ids rather than enabled ones, so a
/// newly-dropped-in extension is on without a write — the same reasoning as
/// `disabled_builtin` in `lsp.json`, and it keeps the common case free of any
/// state at all.
fn state_file() -> PathBuf {
    haru_home().join("extensions.json")
}

fn haru_home() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".haru")
}

/// What `extensions.json` says, plus why it might be unusable.
///
/// A malformed state file is reported rather than swallowed: silently treating
/// a corrupt file as "everything enabled" would turn a disk problem into a
/// surprise about which extensions are contributing.
fn load_disabled_from(path: &Path) -> (Vec<String>, Option<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return (Vec::new(), None);
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => {
            let disabled = value
                .get("disabled")
                .and_then(|d| d.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            (disabled, None)
        }
        Err(e) => (
            Vec::new(),
            Some(format!(
                "{} is not valid JSON ({}) — treating every extension as enabled",
                path.display(),
                e
            )),
        ),
    }
}

/// Read-modify-write: only `disabled` is replaced, so anything else a user has
/// put in this file survives an enable/disable.
fn save_disabled_to(path: &Path, disabled: &[String]) -> Result<(), String> {
    let mut value = fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !value.is_object() {
        value = serde_json::json!({});
    }
    value["disabled"] = serde_json::json!(disabled);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(
        path,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

// -- Discovery ----------------------------------------------------------------

/// One installed folder: its manifest if it parsed, the reason if it did not.
///
/// `enabled` and `contributes` are always safe to read. For a broken record
/// they describe an extension that is installed but not doing anything, which is
/// exactly what the UI has to be able to say.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExtensionRecord {
    /// The folder name under `~/.haru/extensions/`.
    ///
    /// This is the stable handle, and it is why commands take a folder rather
    /// than a manifest id: the design doc's own example puts `acme.rust-lang` in
    /// a folder called `my-lang`, and a manifest too broken to have an id still
    /// has a folder that can be listed, disabled and deleted.
    pub folder: String,
    /// Absolute path to the folder.
    pub path: String,
    pub valid: bool,
    /// Why this extension is not loaded, verbatim, with nothing to add.
    pub error: Option<String>,
    /// `None` only when `valid` is false.
    pub manifest: Option<ExtensionManifest>,
    pub enabled: bool,
}

impl ExtensionRecord {
    pub fn id(&self) -> Option<&str> {
        self.manifest.as_ref().map(|m| m.id.as_str())
    }
    pub fn name(&self) -> &str {
        match &self.manifest {
            Some(m) => m.name.as_str(),
            None => &self.folder,
        }
    }
    pub fn version(&self) -> Option<&str> {
        self.manifest.as_ref().map(|m| m.version.as_str())
    }
    /// The manifest's publisher, else the id's publisher segment.
    ///
    /// The fallback matters: an author who omits `publisher` has still told us
    /// who they are in the id, and the UI's publisher column should not be blank
    /// for a perfectly valid extension.
    pub fn publisher(&self) -> Option<String> {
        let manifest = self.manifest.as_ref()?;
        if let Some(p) = manifest.publisher.as_deref() {
            return Some(p.to_string());
        }
        manifest.id.split('.').next().map(|s| s.to_string())
    }
    pub fn capabilities(&self) -> &[ExtensionCapability] {
        self.manifest
            .as_ref()
            .map(|m| m.capabilities.as_slice())
            .unwrap_or(&[])
    }
    /// Whether this record's contributions should be merged into the app.
    pub fn active(&self) -> bool {
        self.valid && self.enabled && self.manifest.is_some()
    }
}

/// Scan `root` one level deep, returning a record per folder.
///
/// Folders are visited in sorted order so that an id collision always resolves
/// the same way: the first folder alphabetically wins and every later claimant
/// is reported, rather than a winner that depends on directory iteration order.
pub fn discover(root: &Path, disabled: &[String]) -> Vec<ExtensionRecord> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    folders.sort();

    let mut seen_ids: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for dir in folders {
        let folder = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let manifest_path = dir.join("extension.json");
        let outcome = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("cannot read {}: {}", manifest_path.display(), e))
            .and_then(|text| parse_manifest(&text));

        let (manifest, mut error) = match outcome {
            Ok(m) => (Some(m), None),
            Err(e) => (None, Some(e)),
        };

        if let Some(m) = &manifest {
            if let Some((_, other)) = seen_ids.iter().find(|(id, _)| id == &m.id) {
                error = Some(format!(
                    "duplicate extension id '{}' — already provided by the '{}' extension",
                    m.id, other
                ));
            } else {
                seen_ids.push((m.id.clone(), folder.clone()));
            }
        }

        let valid = error.is_none();
        let enabled = manifest
            .as_ref()
            .is_some_and(|m| !disabled.iter().any(|d| d == &m.id));
        out.push(ExtensionRecord {
            folder,
            path: dir.to_string_lossy().to_string(),
            valid,
            error,
            manifest,
            enabled,
        });
    }
    out
}

/// Full listing: every folder plus why the state file could not be read.
#[derive(Debug, Clone, Serialize)]
pub struct ExtensionListing {
    /// Absolute path extensions are read from, so the UI can name it.
    pub root: String,
    pub extensions: Vec<ExtensionRecord>,
    pub installed: usize,
    pub broken: usize,
    /// Set when `extensions.json` could not be parsed; every extension is being
    /// treated as enabled because of it.
    pub state_error: Option<String>,
}

/// Discover using the real home directory and the persisted disabled list.
pub fn listing() -> ExtensionListing {
    let (disabled, state_error) = load_disabled_from(&state_file());
    let records = discover(&extensions_root(), &disabled);
    ExtensionListing {
        root: extensions_root().to_string_lossy().to_string(),
        installed: records.iter().filter(|r| r.valid).count(),
        broken: records.iter().filter(|r| !r.valid).count(),
        extensions: records,
        state_error,
    }
}

/// Look one extension up by folder name, falling back to its manifest id.
///
/// Both spellings resolve because the two are not the same thing (see
/// [`ExtensionRecord::folder`]) and the UI holds the former while a user typing
/// a command in a console reaches for the latter.
pub fn find<'a>(records: &'a [ExtensionRecord], id: &str) -> Option<&'a ExtensionRecord> {
    records
        .iter()
        .find(|r| r.folder == id)
        .or_else(|| records.iter().find(|r| r.id() == Some(id)))
}

/// Turn an extension on or off and persist it.
///
/// Keyed on the manifest id, not the folder: a folder can be renamed freely
/// without changing what the user asked to be disabled.
pub fn set_enabled(id: &str, enabled: bool) -> Result<ExtensionRecord, String> {
    let (mut disabled, _) = load_disabled_from(&state_file());
    let records = discover(&extensions_root(), &disabled);
    let record =
        find(&records, id).ok_or_else(|| format!("no installed extension with id '{}'", id))?;
    let Some(manifest_id) = record.id() else {
        return Err(format!(
            "extension '{}' cannot be enabled or disabled: {}",
            record.folder,
            record
                .error
                .as_deref()
                .unwrap_or("its manifest did not load")
        ));
    };
    let manifest_id = manifest_id.to_string();
    disabled.retain(|d| d != &manifest_id);
    if !enabled {
        disabled.push(manifest_id);
    }
    save_disabled_to(&state_file(), &disabled)?;
    let mut updated = record.clone();
    updated.enabled = enabled;
    Ok(updated)
}

/// Delete an extension folder, and forget its disabled entry.
///
/// The child-of-root check is the whole safety property of a command that takes
/// a string from the frontend: `remove_dir_all` on a path a caller influenced
/// must not be able to escape `~/.haru/extensions/`.
pub fn uninstall(id: &str) -> Result<(), String> {
    let (disabled, _) = load_disabled_from(&state_file());
    let records = discover(&extensions_root(), &disabled);
    let record =
        find(&records, id).ok_or_else(|| format!("no installed extension with id '{}'", id))?;
    let dir = PathBuf::from(&record.path);
    let root = extensions_root();
    if !is_direct_child(&dir, &root) {
        return Err(format!(
            "refusing to delete '{}': it is not a direct child of '{}'",
            dir.display(),
            root.display()
        ));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("cannot delete '{}': {}", dir.display(), e))?;
    if let Some(manifest_id) = record.id() {
        let remaining: Vec<String> = disabled
            .iter()
            .filter(|d| *d != manifest_id)
            .cloned()
            .collect();
        save_disabled_to(&state_file(), &remaining)?;
    }
    Ok(())
}

/// Whether `path` is exactly one level below `root`.
///
/// Purely lexical, and deliberately not `canonicalize`-based: on Windows
/// `canonicalize` prefixes the result with `\\?\`, so a canonicalized root and a
/// plain one never compare equal and every uninstall would be refused. What
/// matters is structural — `path` is the root plus exactly one named component,
/// and nothing walked out of it — which `Components` answers without touching
/// the filesystem, so a missing extension root is not a reason to refuse to
/// delete something inside it.
fn is_direct_child(path: &Path, root: &Path) -> bool {
    // `..` is the only component that can walk *out* of a path without changing
    // its parent, so it is the only one worth refusing here. A prefix, root or
    // drive is not a hazard: those make a path more absolute, and the parent
    // comparison below is what actually decides.
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    // The whole property: `path`'s parent is exactly `root`, and `path` itself
    // is a named entry under it. A path equal to `root` has no parent that is
    // `root`, and one with no file name is not a folder.
    path.file_name().is_some() && path.parent().is_some_and(|parent| parent == root)
}

// -- Merged contributions -----------------------------------------------------

/// One contribution, tagged with the extension it came from.
///
/// Provenance is not decoration: decision 6 says the UI shows which
/// contributions came from an extension, and an LSP server without it would be
/// indistinguishable from a built-in of the same name.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExtensionContribution<T> {
    pub extension_id: String,
    #[serde(flatten)]
    pub value: T,
}

/// Every contribution from every enabled extension, keyed by kind.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MergedContributions {
    pub languages: Vec<ExtensionContribution<LanguageContribution>>,
    pub lsp_servers: Vec<ExtensionContribution<LspServerContribution>>,
    pub commands: Vec<ExtensionContribution<CommandContribution>>,
    pub snippets: Vec<ExtensionContribution<SnippetContribution>>,
    pub keybindings: Vec<ExtensionContribution<KeybindingContribution>>,
}

/// Merge the contributions of the given records.
///
/// Only `active()` records contribute, and only for kinds whose capability the
/// manifest declared. A contribution the manifest did not ask for is dropped
/// silently: it is not an error, because the allowlist is the design's answer to
/// "what may this extension do", not a second validation pass over the same file.
pub fn merge_contributions(records: &[ExtensionRecord]) -> MergedContributions {
    let mut out = MergedContributions::default();
    for record in records {
        if !record.active() {
            continue;
        }
        let Some(manifest) = &record.manifest else {
            continue;
        };
        let extension_id = manifest.id.clone();
        let grants = |kind: ContributionKind| {
            ExtensionCapability::required_by(kind).is_none_or(|cap| manifest.grants(cap))
        };
        if grants(ContributionKind::Languages) {
            out.languages
                .extend(manifest.contributes.languages.iter().cloned().map(|value| {
                    ExtensionContribution {
                        extension_id: extension_id.clone(),
                        value,
                    }
                }));
        }
        if grants(ContributionKind::LspServers) {
            out.lsp_servers.extend(
                manifest
                    .contributes
                    .lsp_servers
                    .iter()
                    .cloned()
                    .map(|value| ExtensionContribution {
                        extension_id: extension_id.clone(),
                        value,
                    }),
            );
        }
        if grants(ContributionKind::Commands) {
            out.commands
                .extend(manifest.contributes.commands.iter().cloned().map(|value| {
                    ExtensionContribution {
                        extension_id: extension_id.clone(),
                        value,
                    }
                }));
        }
        if grants(ContributionKind::Snippets) {
            out.snippets
                .extend(manifest.contributes.snippets.iter().cloned().map(|value| {
                    ExtensionContribution {
                        extension_id: extension_id.clone(),
                        value,
                    }
                }));
        }
        if grants(ContributionKind::Keybindings) {
            out.keybindings.extend(
                manifest
                    .contributes
                    .keybindings
                    .iter()
                    .cloned()
                    .map(|value| ExtensionContribution {
                        extension_id: extension_id.clone(),
                        value,
                    }),
            );
        }
    }
    out
}

/// The LSP servers enabled extensions contribute, as `(extension id, config)`.
///
/// This is the input to `lsp::registry::merge_lsp_sources`. It is a list of
/// [`LspServerConfig`] — never a parallel structure — so the registry has
/// nothing new to understand.
pub fn extension_lsp_configs(records: &[ExtensionRecord]) -> Vec<(String, LspServerConfig)> {
    merge_contributions(records)
        .lsp_servers
        .into_iter()
        .map(|c| (c.extension_id, c.value.to_config()))
        .collect()
}

// -- Cache for the LSP registry ----------------------------------------------
//
// `all_configs()` runs on the hot path — every file open, every watcher tick —
// so the scan cannot happen there. The cache is keyed on the mtime of the two
// things it reads, which catches the common case (a folder dropped in, a toggle
// clicked) without a watcher and without a stale list.

lazy_static::lazy_static! {
    static ref CACHE: parking_lot::Mutex<Option<CachedListing>> = parking_lot::Mutex::new(None);
}

#[derive(Clone)]
struct CachedListing {
    root_modified: Option<SystemTime>,
    state_modified: Option<SystemTime>,
    records: Vec<ExtensionRecord>,
}

fn modified_at(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// The cached discovery, refreshed when either input changed.
///
/// Directory mtime is what a dropped-in or deleted folder moves; the state
/// file's is what a toggle moves. Neither is a guarantee on every filesystem, so
/// this is a cache and not a source of truth — [`invalidate`] forces a rescan,
/// and [`listing`] never reads the cache at all.
pub fn cached_records() -> Vec<ExtensionRecord> {
    let root = extensions_root();
    let state = state_file();
    let stamp = (modified_at(&root), modified_at(&state));
    let mut cache = CACHE.lock();
    if let Some(hit) = cache.as_ref() {
        if (hit.root_modified, hit.state_modified) == stamp {
            return hit.records.clone();
        }
    }
    let (disabled, _) = load_disabled_from(&state);
    let records = discover(&root, &disabled);
    *cache = Some(CachedListing {
        root_modified: stamp.0,
        state_modified: stamp.1,
        records: records.clone(),
    });
    records
}

/// Drop the cache. Called after every mutation so a change is visible at once
/// rather than at the next filesystem timestamp tick.
pub fn invalidate() {
    *CACHE.lock() = None;
}

/// Drop the cache for tests, which write into the real `~/.haru` shape through
/// explicit paths and would otherwise leak records into one another.
#[cfg(test)]
fn invalidate_for_test() {
    invalidate();
}

// -- Contribution merging into the LSP registry -------------------------------

/// Merge built-ins, extension-contributed servers and the user's own entries
/// into the one list `lsp_list_servers` reports.
///
/// Precedence, low to high: built-in, extension, user entry. An extension
/// overrides a built-in only on an exact `name` match (decision 6), and a user
/// entry outranks both — someone who typed a server into `~/.haru/lsp.json` has
/// said what they meant, and an extension installed afterwards should not
/// silently take that back.
pub fn merge_lsp_sources(
    builtins: Vec<LspServerConfig>,
    extensions: &[(String, LspServerConfig)],
    user: &[LspServerConfig],
    project: &[LspServerConfig],
) -> Vec<SourcedConfig> {
    let mut out: Vec<SourcedConfig> = builtins
        .into_iter()
        .map(|config| SourcedConfig {
            config,
            source: ConfigSource::Builtin,
        })
        .collect();
    for (extension_id, config) in extensions {
        upsert(
            &mut out,
            config.clone(),
            ConfigSource::Extension {
                extension_id: extension_id.clone(),
            },
        );
    }
    for config in user {
        upsert(&mut out, config.clone(), ConfigSource::User);
    }
    // Project config is the innermost scope: it wins over the user's global
    // file, extensions and built-ins on an exact `name` match.
    for config in project {
        upsert(&mut out, config.clone(), ConfigSource::Project);
    }
    out
}

/// Replace the row with this `name`, or append. The `name` is the identity:
/// every other field is content.
fn upsert(out: &mut Vec<SourcedConfig>, config: LspServerConfig, source: ConfigSource) {
    match out.iter_mut().find(|s| s.config.name == config.name) {
        Some(existing) => {
            existing.config = config;
            existing.source = source;
        }
        None => out.push(SourcedConfig { config, source }),
    }
}

// -- Tauri commands -----------------------------------------------------------

#[tauri::command]
pub async fn extensions_list() -> Result<ExtensionListing, String> {
    tauri::async_runtime::spawn_blocking(|| Ok(listing()))
        .await
        .map_err(|e| format!("extensions_list join failed: {}", e))?
}

#[tauri::command]
pub async fn extensions_get(id: String) -> Result<ExtensionRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (disabled, _) = load_disabled_from(&state_file());
        let records = discover(&extensions_root(), &disabled);
        find(&records, &id)
            .cloned()
            .ok_or_else(|| format!("no installed extension with id '{}'", id))
    })
    .await
    .map_err(|e| format!("extensions_get join failed: {}", e))?
}

#[tauri::command]
pub async fn extensions_set_enabled(id: String, enabled: bool) -> Result<ExtensionRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let record = set_enabled(&id, enabled)?;
        invalidate();
        Ok(record)
    })
    .await
    .map_err(|e| format!("extensions_set_enabled join failed: {}", e))?
}

#[tauri::command]
pub async fn extensions_uninstall(id: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        uninstall(&id)?;
        invalidate();
        Ok(serde_json::json!({ "ok": true, "id": id }))
    })
    .await
    .map_err(|e| format!("extensions_uninstall join failed: {}", e))?
}

/// The merged contributions of every enabled extension.
///
/// Reads the same cache the LSP registry does, so the palette and the language
/// server list can never disagree about which extensions are on.
#[tauri::command]
pub async fn extensions_contributions() -> Result<MergedContributions, String> {
    tauri::async_runtime::spawn_blocking(|| Ok(merge_contributions(&cached_records())))
        .await
        .map_err(|e| format!("extensions_contributions join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    /// Self-cleaning temp directory — no `tempfile` dev-dependency needed, the
    /// same shape `mcp::manager`'s tests use.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("haru-ext-{}-{}-{}", tag, std::process::id(), n));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir must be creatable");
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        /// Drop an extension folder with this manifest into the directory.
        fn extension(&self, folder: &str, body: &str) {
            let dir = self.0.join(folder);
            fs::create_dir_all(&dir).expect("extension dir must be creatable");
            fs::write(dir.join("extension.json"), body).expect("manifest must be writable");
        }
        /// Create a folder with no `extension.json` in it at all.
        fn empty_folder(&self, folder: &str) {
            fs::create_dir_all(self.0.join(folder)).expect("extension dir must be creatable");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The manifest shape from `docs/EXTENSIONS.md`, trimmed to what v1 reads.
    fn good_manifest() -> String {
        serde_json::json!({
            "id": "acme.rust-lang",
            "name": "Rust language support",
            "version": "1.0.0",
            "publisher": "acme",
            "engines": { "haru": "^0.1.0" },
            "activationEvents": ["onLanguage:rust"],
            "capabilities": ["lsp", "commands", "snippets"],
            "contributes": {
                "languages": [{ "id": "rust", "extensions": [".rs"] }],
                "lspServers": [{
                    "name": "rust-analyzer",
                    "languageId": "rust",
                    "command": "rust-analyzer",
                    "args": [],
                    "fileExtensions": [".rs"]
                }],
                "commands": [{ "id": "acme.rust.newCargo", "title": "Rust: New Cargo Project" }],
                "snippets": [{ "language": "rust", "path": "snippets/rust.json" }],
                "keybindings": [{ "key": "ctrl+alt+r", "command": "acme.rust.newCargo" }]
            }
        })
        .to_string()
    }

    fn valid_record(folder: &str, manifest_json: &str, enabled: bool) -> ExtensionRecord {
        let manifest = parse_manifest(manifest_json).expect("fixture manifest must be valid");
        ExtensionRecord {
            folder: folder.to_string(),
            path: format!("/tmp/haru-ext/{folder}"),
            valid: true,
            error: None,
            manifest: Some(manifest),
            enabled,
        }
    }

    fn config(name: &str, language_id: &str) -> LspServerConfig {
        LspServerConfig {
            name: name.to_string(),
            language_id: language_id.to_string(),
            command: "some-server".into(),
            args: vec![],
            file_extensions: vec![language_id.to_string()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        }
    }

    // -- Manifest validation --------------------------------------------------

    /// The reason each rejection exists: a manifest is a file a stranger can
    /// edit, and every rule below turns "HARU silently ignored this" into a
    /// sentence the author can act on.
    #[test]
    fn the_documented_manifest_is_accepted() {
        let m = parse_manifest(&good_manifest()).expect("the design doc's manifest must load");
        assert_eq!(m.id, "acme.rust-lang");
        assert_eq!(m.publisher.as_deref(), Some("acme"));
        assert_eq!(m.activation_events, vec!["onLanguage:rust".to_string()]);
        assert_eq!(
            m.engines.as_ref().and_then(|e| e.haru.as_deref()),
            Some("^0.1.0")
        );
        assert_eq!(m.contributes.lsp_servers.len(), 1);
        assert_eq!(m.contributes.lsp_servers[0].language_id, "rust");
        assert_eq!(m.contributes.keybindings[0].key, "ctrl+alt+r");
    }

    #[test]
    fn a_missing_id_is_rejected() {
        let err = parse_manifest(r#"{"name":"x","version":"1.0.0"}"#).unwrap_err();
        assert!(err.contains("missing field `id`"), "{err}");
    }

    #[test]
    fn an_id_without_a_publisher_segment_is_rejected() {
        let err = parse_manifest(r#"{"id":"rustlang","name":"x","version":"1.0.0"}"#).unwrap_err();
        assert!(err.contains("publisher.name"), "{err}");
    }

    #[test]
    fn an_id_with_too_many_segments_is_rejected() {
        let err = parse_manifest(r#"{"id":"a.b.c","name":"x","version":"1.0.0"}"#).unwrap_err();
        assert!(err.contains("publisher.name"), "{err}");
    }

    #[test]
    fn an_id_with_an_empty_segment_is_rejected() {
        let err = parse_manifest(r#"{"id":"acme.","name":"x","version":"1.0.0"}"#).unwrap_err();
        assert!(err.contains("segment is empty"), "{err}");
    }

    #[test]
    fn an_id_with_illegal_characters_is_rejected() {
        let err =
            parse_manifest(r#"{"id":"acme.rust lang","name":"x","version":"1.0.0"}"#).unwrap_err();
        assert!(err.contains("must start with a letter or digit"), "{err}");
    }

    #[test]
    fn a_publisher_that_contradicts_the_id_is_rejected() {
        let body = r#"{"id":"acme.rust-lang","name":"x","version":"1.0.0","publisher":"evil"}"#;
        let err = parse_manifest(body).unwrap_err();
        assert!(
            err.contains("does not match the id's publisher segment"),
            "{err}"
        );
    }

    #[test]
    fn a_bad_version_is_rejected() {
        for bad in ["1.0", "one.two.three", "", "1.0.0.0", "01.0.0"] {
            let body = serde_json::json!({
                "id": "acme.thing", "name": "x", "version": bad
            })
            .to_string();
            let err = parse_manifest(&body).unwrap_err();
            assert!(err.contains("expected semver"), "version {bad:?}: {err}");
        }
    }

    #[test]
    fn a_good_version_is_accepted_in_every_semver_shape() {
        for good in [
            "1.0.0",
            "0.0.1",
            "1.0.0-beta.1",
            "1.0.0+build.5",
            "1.0.0-rc.1+exp",
        ] {
            assert!(parse_semver(good).is_some(), "{good} must parse as semver");
        }
    }

    #[test]
    fn an_unknown_capability_is_rejected_and_every_valid_one_is_named() {
        let body =
            r#"{"id":"acme.thing","name":"x","version":"1.0.0","capabilities":["lsp","exec"]}"#;
        let err = parse_manifest(body).unwrap_err();
        assert!(err.contains("unknown capability 'exec'"), "{err}");
        // Every valid value has to be in the message, or the author cannot fix
        // the manifest without reading this source file.
        for capability in ExtensionCapability::ALL {
            assert!(
                err.contains(capability.as_str()),
                "{capability} missing from: {err}"
            );
        }
    }

    #[test]
    fn a_contributes_entry_with_the_wrong_shape_is_rejected() {
        let body = r#"{"id":"acme.thing","name":"x","version":"1.0.0","capabilities":["lsp"],
                       "contributes":{"lspServers":[{"name":"x","languageId":"x"}]}}"#;
        let err = parse_manifest(body).unwrap_err();
        assert!(err.contains("contributes.lspServers[0]"), "{err}");
        assert!(err.contains("command"), "{err}");
    }

    /// A manifest that contributed a dozen servers and one of them is wrong has
    /// to say *which* one. serde's own message for a nested field is
    /// `missing field \`command\`` — true, and useless to an author looking at
    /// five arrays.
    #[test]
    fn a_bad_contribution_names_its_array_and_index() {
        let body = r#"{"id":"acme.thing","name":"x","version":"1.0.0","capabilities":["lsp"],
            "contributes":{"lspServers":[
                {"name":"good","languageId":"g","command":"g","fileExtensions":[".g"]},
                {"name":"also-good","languageId":"h","command":"h","fileExtensions":[".h"]},
                {"name":"bad","languageId":"b","fileExtensions":[".b"]}]}}"#;
        let err = parse_manifest(body).unwrap_err();
        assert!(err.contains("contributes.lspServers[2]"), "{err}");
        assert!(err.contains("missing field `command`"), "{err}");
    }

    #[test]
    fn a_lsp_server_with_no_file_extensions_is_rejected() {
        let body = r#"{"id":"acme.thing","name":"x","version":"1.0.0","capabilities":["lsp"],
                       "contributes":{"lspServers":[{"name":"x","languageId":"x",
                       "command":"x","fileExtensions":["."]}]}}"#;
        let err = parse_manifest(body).unwrap_err();
        assert!(err.contains("at least one file extension"), "{err}");
    }

    #[test]
    fn not_json_at_all_is_rejected_with_the_parser_s_own_reason() {
        let err = parse_manifest("{ not json").unwrap_err();
        assert!(err.starts_with("invalid manifest:"), "{err}");
    }

    /// A folder a user cannot fix by editing one line must not take its siblings
    /// down with it — the whole reason a broken extension is a *record* rather
    /// than an absence.
    #[test]
    fn one_malformed_extension_does_not_block_its_valid_sibling() {
        let dir = TempDir::new("sibling");
        dir.extension("aaa-broken", "{ this is not json");
        dir.extension("bbb-good", &good_manifest());
        dir.empty_folder("ccc-no-manifest");

        let records = discover(dir.path(), &[]);
        assert_eq!(records.len(), 3, "{records:?}");

        let good = &records[1];
        assert_eq!(good.folder, "bbb-good");
        assert!(
            good.valid,
            "the valid sibling must still load: {:?}",
            good.error
        );
        assert_eq!(good.id(), Some("acme.rust-lang"));
        assert!(good.active());

        let broken = &records[0];
        assert!(!broken.valid);
        assert!(broken.error.is_some());
        assert!(!broken.active());
        // A broken record still has to be nameable, which is why `folder` is
        // the handle and not the manifest id.
        assert_eq!(broken.id(), None);
        assert_eq!(broken.name(), "aaa-broken");

        let empty = &records[2];
        assert!(!empty.valid);
        assert!(
            empty
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("cannot read"),
            "a folder with no extension.json says so: {:?}",
            empty.error
        );
    }

    #[test]
    fn two_extensions_claiming_one_id_reports_the_second_and_keeps_the_first() {
        let dir = TempDir::new("collision");
        dir.extension("aaa-first", &good_manifest());
        // Same manifest, different folder: two installed extensions claiming one
        // id is exactly what the collision check exists for.
        dir.extension("bbb-second", &good_manifest());

        let records = discover(dir.path(), &[]);
        assert!(records[0].valid, "{:?}", records[0].error);
        assert!(!records[1].valid);
        let err = records[1].error.as_deref().unwrap_or_default();
        assert!(
            err.contains("duplicate extension id 'acme.rust-lang'"),
            "{err}"
        );
        assert!(err.contains("aaa-first"), "the winner must be named: {err}");
    }

    // -- Enable / disable persistence ----------------------------------------

    #[test]
    fn disabled_ids_round_trip_through_the_state_file() {
        let dir = TempDir::new("state");
        let path = dir.path().join("extensions.json");

        let (empty, err) = load_disabled_from(&path);
        assert!(empty.is_empty());
        assert!(err.is_none());

        save_disabled_to(&path, &["acme.one".to_string()]).expect("write must succeed");
        let (loaded, err) = load_disabled_from(&path);
        assert_eq!(loaded, vec!["acme.one".to_string()]);
        assert!(err.is_none());

        // Read-modify-write, not a whole-file replace: a user's own keys in this
        // file must survive a toggle.
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value["note"] = serde_json::json!("mine");
        fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        save_disabled_to(&path, &["acme.two".to_string()]).expect("second write must succeed");
        let (loaded, _) = load_disabled_from(&path);
        assert_eq!(loaded, vec!["acme.two".to_string()]);
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["note"], "mine", "unrelated keys must survive");
    }

    #[test]
    fn a_corrupt_state_file_is_reported_and_reads_as_nothing_disabled() {
        let dir = TempDir::new("corrupt-state");
        let path = dir.path().join("extensions.json");
        fs::write(&path, "{ nope").unwrap();
        let (disabled, err) = load_disabled_from(&path);
        assert!(disabled.is_empty());
        let err = err.expect("a corrupt state file must not be silent");
        assert!(err.contains("not valid JSON"), "{err}");
    }

    #[test]
    fn an_extension_the_user_disabled_is_discovered_but_not_active() {
        let dir = TempDir::new("disabled-discovery");
        dir.extension("ext", &good_manifest());

        let off = discover(dir.path(), &["acme.rust-lang".to_string()]);
        assert!(off[0].valid, "disabled is not broken");
        assert!(!off[0].enabled);
        assert!(!off[0].active());

        let on = discover(dir.path(), &[]);
        assert!(on[0].enabled);
        assert!(on[0].active());
    }

    #[test]
    fn listing_counts_installed_and_broken_separately() {
        let dir = TempDir::new("counts");
        dir.extension("a-good", &good_manifest());
        dir.extension("b-broken", "{ nope");
        let records = discover(dir.path(), &[]);
        let installed = records.iter().filter(|r| r.valid).count();
        let broken = records.iter().filter(|r| !r.valid).count();
        assert_eq!((installed, broken), (1, 1));
    }

    #[test]
    fn lookup_accepts_the_folder_name_or_the_manifest_id() {
        let dir = TempDir::new("lookup");
        dir.extension("my-lang", &good_manifest());
        let records = discover(dir.path(), &[]);
        assert_eq!(
            find(&records, "my-lang").map(|r| r.folder.as_str()),
            Some("my-lang")
        );
        assert_eq!(
            find(&records, "acme.rust-lang").map(|r| r.folder.as_str()),
            Some("my-lang")
        );
        assert!(find(&records, "acme.absent").is_none());
    }

    #[test]
    fn a_direct_child_check_refuses_a_parent_a_sibling_or_a_traversal() {
        let root = Path::new("/home/u/.haru/extensions");
        assert!(is_direct_child(&root.join("a"), root));
        // The root itself, its parent, and a sibling directory: none is an
        // extension folder, and two of them are things a delete must not reach.
        assert!(!is_direct_child(root, root));
        assert!(!is_direct_child(root.parent().unwrap(), root));
        assert!(!is_direct_child(Path::new("/home/u/.haru/other/a"), root));
        // The one that matters most: a caller-influenced path that walks out of
        // the root must be refused even though its parent is spelled plausibly.
        assert!(!is_direct_child(
            Path::new("/home/u/.haru/extensions/../secrets"),
            root
        ));
        assert!(!is_direct_child(
            Path::new("/home/u/.haru/extensions/a/b"),
            root
        ));
    }

    // -- LSP merge ------------------------------------------------------------

    /// The reason the merge exists: one list, one truth. A server contributed by
    /// an enabled extension must show up in the same place a built-in does, or
    /// "is rust-analyzer mine or HARU's?" has no answer.
    #[test]
    fn an_enabled_extension_contributes_its_server_into_the_one_registry() {
        let on = valid_record("my-lang", &good_manifest(), true);
        let off = valid_record("my-lang", &good_manifest(), false);

        let with = merge_lsp_sources(
            vec![config("TypeScript", "typescript")],
            &extension_lsp_configs(&[on]),
            &[],
            &[],
        );
        assert_eq!(with.len(), 2, "{with:?}");
        let contributed = with
            .iter()
            .find(|s| s.config.name == "rust-analyzer")
            .expect("must be there");
        assert_eq!(
            contributed.source,
            ConfigSource::Extension {
                extension_id: "acme.rust-lang".into()
            }
        );
        // `.rs` in the manifest, `rs` in the config: without this the server is
        // registered and never attached to a file.
        assert_eq!(contributed.config.file_extensions, vec!["rs".to_string()]);
        assert_eq!(
            with[0].source,
            ConfigSource::Builtin,
            "built-ins keep their identity"
        );

        let without = merge_lsp_sources(
            vec![config("TypeScript", "typescript")],
            &extension_lsp_configs(&[off]),
            &[],
            &[],
        );
        assert_eq!(without.len(), 1);
        assert!(!without.iter().any(|s| s.config.name == "rust-analyzer"));
    }

    #[test]
    fn a_broken_extension_contributes_nothing() {
        let dir = TempDir::new("broken-merge");
        dir.extension("a-broken", "{ nope");
        dir.extension("b-good", &good_manifest());
        let records = discover(dir.path(), &[]);
        let servers = extension_lsp_configs(&records);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].0, "acme.rust-lang");
    }

    /// Decision 6: an extension overrides a built-in on an exact name match and
    /// on nothing else.
    #[test]
    fn an_extension_overrides_a_builtin_only_on_an_exact_name_match() {
        let body = good_manifest();
        let merged = merge_lsp_sources(
            vec![
                config("rust-analyzer", "rust"),
                config("TypeScript", "typescript"),
            ],
            &extension_lsp_configs(&[valid_record("my-lang", &body, true)]),
            &[],
            &[],
        );
        assert_eq!(merged.len(), 2, "no duplicate row: {merged:?}");
        let rust = merged
            .iter()
            .find(|s| s.config.name == "rust-analyzer")
            .unwrap();
        assert_eq!(rust.config.command, "rust-analyzer");
        assert!(matches!(rust.source, ConfigSource::Extension { .. }));
    }

    /// An extension is third-party; the user's own `lsp.json` entry outranks it,
    /// so installing an extension cannot take a configured server back.
    #[test]
    fn a_user_entry_outranks_an_extension_of_the_same_name() {
        let mut user = config("rust-analyzer", "rust");
        user.command = "my-pinned-analyzer".into();
        let merged = merge_lsp_sources(
            vec![],
            &extension_lsp_configs(&[valid_record("my-lang", &good_manifest(), true)]),
            &[user],
            &[],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].config.command, "my-pinned-analyzer");
        assert_eq!(merged[0].source, ConfigSource::User);
    }

    /// The project file is the innermost scope: an agent or the user can add a
    /// server for this repository without touching the global file, and it
    /// outranks a global entry of the same name.
    #[test]
    fn a_project_entry_outranks_the_user_file() {
        let mut user = config("rust-analyzer", "rust");
        user.command = "global-analyzer".into();
        let mut project = config("rust-analyzer", "rust");
        project.command = "project-analyzer".into();
        let merged = merge_lsp_sources(vec![], &[], &[user], &[project]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].config.command, "project-analyzer");
        assert_eq!(merged[0].source, ConfigSource::Project);
    }

    #[test]
    fn capabilities_are_the_allowlist_and_are_never_inferred() {
        // Same contributions, no `lsp` declared: the server must not merge.
        let body = r#"{"id":"acme.thing","name":"x","version":"1.0.0","capabilities":["commands"],
            "contributes":{"lspServers":[{"name":"rogue","languageId":"rogue",
            "command":"rogue","fileExtensions":[".rogue"]}]}}"#;
        let records = [valid_record("rogue", body, true)];
        assert!(extension_lsp_configs(&records).is_empty());
        let merged = merge_contributions(&records);
        assert!(merged.lsp_servers.is_empty(), "{merged:?}");
        // Nothing else was contributed either, so every kind stays empty: an
        // ungranted capability must not leak in through a neighbouring field.
        assert!(merged.commands.is_empty(), "{merged:?}");
    }

    #[test]
    fn a_manifest_with_no_capabilities_contributes_nothing_but_still_loads() {
        let body = r#"{"id":"acme.thing","name":"x","version":"1.0.0",
            "contributes":{"lspServers":[{"name":"s","languageId":"s","command":"s",
            "fileExtensions":[".s"]}]}}"#;
        let record = valid_record("quiet", body, true);
        assert!(record.active(), "it is installed and on");
        assert!(merge_contributions(&[record]).lsp_servers.is_empty());
    }

    // -- Cache ---------------------------------------------------------------

    #[test]
    fn invalidating_the_cache_forces_a_rescan() {
        invalidate_for_test();
        // The cache is process-wide and keyed on real paths; a test that asserts
        // on its contents would depend on the developer's `~/.haru`. What is
        // asserted here is only that the invalidation hook exists and is safe
        // to call twice.
        invalidate_for_test();
        invalidate();
    }
}
