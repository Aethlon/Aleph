//! Cross-harness skill discovery and HARU-owned activation state.
//!
//! This module is the W5 slice that unifies the places an Agent Skills skill can
//! live. It scans the portable global roots of the agent ecosystem, the project
//! roots of a checkout, and user-configured extra roots, then:
//!
//! - deduplicates identical content (same name + same content hash) while
//!   keeping every source reference,
//! - lets a project skill override a global skill with the same name,
//! - applies HARU's enabled/disabled/pinned state from
//!   `~/.haru/skill-registry.json` (HARU's own file; no other harness's
//!   directory is ever written).
//!
//! Safety properties:
//!
//! - Home resolution is explicit and cross-platform (`USERPROFILE`, then
//!   `HOMEDRIVE`+`HOMEPATH`, then `HOME`).
//! - A discovered file must canonicalize inside the canonical skills root, so a
//!   symlink cannot escape the root.
//! - Discovery is bounded (file size, files per root, total files).
//! - Only `SKILL.md` text is read. Nothing is executed.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::loader::portable_metadata;

/// Version of the HARU registry file schema.
pub const REGISTRY_VERSION: u32 = 1;

/// HARU-owned registry file name, stored under `~/.haru`.
pub const REGISTRY_FILE: &str = "skill-registry.json";

/// Default maximum size of one `SKILL.md`.
pub const DEFAULT_MAX_SKILL_BYTES: u64 = 256 * 1024;
/// Default maximum number of skills read from one root.
pub const DEFAULT_MAX_FILES_PER_ROOT: usize = 512;
/// Default maximum number of skills read across every root.
pub const DEFAULT_MAX_TOTAL_FILES: usize = 2048;

/// Maximum directory depth below a skills root. Standard skills are
/// `<root>/<skill>/SKILL.md`; the extra depth leaves room for grouped layouts
/// without allowing an unbounded walk.
const MAX_DEPTH: usize = 8;

/// Whether a skill came from a user-global root or the project checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkillScope {
    Global,
    Project,
}

impl SkillScope {
    pub fn as_str(self) -> &'static str {
        match self {
            SkillScope::Global => "global",
            SkillScope::Project => "project",
        }
    }
}

/// Which harness's directory a skill was found in. This is provenance only; it
/// never changes trust or permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillHarness {
    Agents,
    Haru,
    Claude,
    Opencode,
    Codex,
    Pi,
    Custom,
}

impl SkillHarness {
    pub fn as_str(self) -> &'static str {
        match self {
            SkillHarness::Agents => "agents",
            SkillHarness::Haru => "haru",
            SkillHarness::Claude => "claude",
            SkillHarness::Opencode => "opencode",
            SkillHarness::Codex => "codex",
            SkillHarness::Pi => "pi",
            SkillHarness::Custom => "custom",
        }
    }
}

/// One place a skill was found. All origins survive deduplication.
#[derive(Debug, Clone)]
pub struct SkillOrigin {
    /// Canonical path to the `SKILL.md`.
    pub path: PathBuf,
    /// Canonical skills root the file was found under.
    pub root: PathBuf,
    pub scope: SkillScope,
    pub harness: SkillHarness,
    /// Name the file itself declared (frontmatter or directory name).
    pub declared_name: String,
}

/// One resolved skill after deduplication and name precedence.
#[derive(Debug, Clone)]
pub struct SkillRecord {
    /// Winning skill name.
    pub name: String,
    /// Description from the winning origin.
    pub description: String,
    /// SHA-256 of the normalized winning content.
    pub content_hash: String,
    /// Scope of the winning origin.
    pub scope: SkillScope,
    /// Every origin that provided this exact content. First entry is the
    /// winning origin.
    pub origins: Vec<SkillOrigin>,
    /// Origins with the same name but different content that lost precedence.
    pub overridden: Vec<SkillOrigin>,
    /// HARU activation state.
    pub enabled: bool,
    /// HARU activation state. Pinned skills are kept for the activation layer.
    pub pinned: bool,
}

impl SkillRecord {
    /// The origin whose content the record represents.
    pub fn winning_origin(&self) -> &SkillOrigin {
        // discover_skills never produces an empty origins list.
        &self.origins[0]
    }
}

/// Result of discovery. Deterministic and sorted by skill name.
#[derive(Debug, Clone, Default)]
pub struct SkillRegistry {
    pub skills: Vec<SkillRecord>,
}

impl SkillRegistry {
    pub fn get(&self, name: &str) -> Option<&SkillRecord> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    pub fn enabled(&self) -> impl Iterator<Item = &SkillRecord> {
        self.skills.iter().filter(|skill| skill.enabled)
    }

    pub fn disabled_count(&self) -> usize {
        self.skills.iter().filter(|skill| !skill.enabled).count()
    }
}

fn default_true() -> bool {
    true
}

fn registry_version() -> u32 {
    REGISTRY_VERSION
}

/// HARU-owned state for one skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillState {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub pinned: bool,
}

impl Default for SkillState {
    fn default() -> Self {
        Self {
            enabled: true,
            pinned: false,
        }
    }
}

/// Contents of `~/.haru/skill-registry.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryState {
    #[serde(default = "registry_version")]
    pub version: u32,
    #[serde(default)]
    pub skills: BTreeMap<String, SkillState>,
}

impl Default for RegistryState {
    fn default() -> Self {
        Self {
            version: REGISTRY_VERSION,
            skills: BTreeMap::new(),
        }
    }
}

impl RegistryState {
    pub fn state_for(&self, name: &str) -> SkillState {
        self.skills.get(name).cloned().unwrap_or_default()
    }
}

/// Resource bounds for discovery.
#[derive(Debug, Clone)]
pub struct DiscoveryLimits {
    pub max_file_bytes: u64,
    pub max_files_per_root: usize,
    pub max_total_files: usize,
}

impl Default for DiscoveryLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_SKILL_BYTES,
            max_files_per_root: DEFAULT_MAX_FILES_PER_ROOT,
            max_total_files: DEFAULT_MAX_TOTAL_FILES,
        }
    }
}

/// Inputs to [`discover_skills`]. Explicit paths keep the function testable and
/// free of writes; callers decide where home and the project are.
#[derive(Debug, Clone)]
pub struct DiscoveryOptions {
    pub home: Option<PathBuf>,
    pub project_dir: Option<PathBuf>,
    /// Extra global roots from HARU config (`skill_dirs`).
    pub custom_global_dirs: Vec<PathBuf>,
    pub state: RegistryState,
    pub limits: DiscoveryLimits,
}

impl DiscoveryOptions {
    pub fn new(home: Option<PathBuf>, project_dir: Option<PathBuf>) -> Self {
        Self {
            home,
            project_dir,
            custom_global_dirs: Vec::new(),
            state: RegistryState::default(),
            limits: DiscoveryLimits::default(),
        }
    }

    pub fn with_custom_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.custom_global_dirs = dirs;
        self
    }

    pub fn with_state(mut self, state: RegistryState) -> Self {
        self.state = state;
        self
    }
}

/// Resolve the user's home directory. Windows uses `USERPROFILE` (falling back
/// to `HOMEDRIVE`+`HOMEPATH`); Unix uses `HOME`. `HOME` remains the final
/// fallback on every platform.
pub fn home_dir() -> Option<PathBuf> {
    home_from_lookup(|name| std::env::var_os(name))
}

fn home_from_lookup(mut get: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(profile) = get("USERPROFILE").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    if let (Some(drive), Some(path)) = (
        get("HOMEDRIVE").filter(|value| !value.is_empty()),
        get("HOMEPATH").filter(|value| !value.is_empty()),
    ) {
        let mut home = PathBuf::from(drive);
        home.push(path);
        return Some(home);
    }
    get("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[derive(Debug, Clone)]
struct RootSpec {
    path: PathBuf,
    scope: SkillScope,
    harness: SkillHarness,
}

/// Global roots in increasing precedence order. HARU's own root wins among the
/// built-in harnesses, and configured custom roots win last.
fn global_roots(home: &Path, custom: &[PathBuf]) -> Vec<RootSpec> {
    let mut roots: Vec<RootSpec> = [
        (".agents/skills", SkillHarness::Agents),
        (".claude/skills", SkillHarness::Claude),
        (".config/opencode/skills", SkillHarness::Opencode),
        (".codex/skills", SkillHarness::Codex),
        (".pi/agent/skills", SkillHarness::Pi),
        (".haru/skills", SkillHarness::Haru),
    ]
    .iter()
    .map(|(relative, harness)| RootSpec {
        path: home.join(relative),
        scope: SkillScope::Global,
        harness: *harness,
    })
    .collect();
    roots.extend(custom.iter().map(|path| RootSpec {
        path: path.clone(),
        scope: SkillScope::Global,
        harness: SkillHarness::Custom,
    }));
    roots
}

/// Project roots in increasing precedence order. HARU's own project root wins.
fn project_roots(project: &Path) -> Vec<RootSpec> {
    [
        (".pi/skills", SkillHarness::Pi),
        (".opencode/skills", SkillHarness::Opencode),
        (".claude/skills", SkillHarness::Claude),
        (".agents/skills", SkillHarness::Agents),
        (".haru/skills", SkillHarness::Haru),
    ]
    .iter()
    .map(|(relative, harness)| RootSpec {
        path: project.join(relative),
        scope: SkillScope::Project,
        harness: *harness,
    })
    .collect()
}

fn is_skippable_dir(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    name.starts_with('.') || name == "node_modules" || name == "target"
}

/// Normalize line endings and surrounding whitespace before hashing so the same
/// skill copied across operating systems deduplicates.
fn normalized_content(raw: &str) -> String {
    raw.trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .trim_end()
        .to_string()
}

fn content_hash(raw: &str) -> String {
    let normalized = normalized_content(raw);
    let digest = Sha256::digest(normalized.as_bytes());
    hex::encode(digest)
}

struct RawSkill {
    name: String,
    description: String,
    hash: String,
    origin: SkillOrigin,
    priority: u64,
}

/// Read bounded `SKILL.md` files below one root.
fn scan_root(
    spec: &RootSpec,
    priority_base: u64,
    limits: &DiscoveryLimits,
    remaining: &mut usize,
    out: &mut Vec<RawSkill>,
) {
    if *remaining == 0 {
        return;
    }
    let root = &spec.path;
    if !root.is_dir() {
        return;
    }
    let Ok(canonical_root) = root.canonicalize() else {
        return;
    };

    let walker = walkdir::WalkDir::new(root)
        .min_depth(1)
        .max_depth(MAX_DEPTH)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_skippable_dir(entry.file_name()));

    let mut per_root = 0usize;
    for entry in walker.flatten() {
        if per_root >= limits.max_files_per_root || *remaining == 0 {
            break;
        }
        if !entry.file_type().is_file() || !entry.file_name().eq_ignore_ascii_case("SKILL.md") {
            continue;
        }
        // Canonicalize and require the file to stay inside the canonical root.
        // `follow_links(false)` already refuses symlinked files/directories, but
        // this check keeps the boundary explicit if that ever changes.
        let Ok(canonical) = entry.path().canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&canonical_root) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() || metadata.len() > limits.max_file_bytes {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&canonical) else {
            continue;
        };
        if raw.len() as u64 > limits.max_file_bytes {
            continue;
        }
        let (name, description, _body) = portable_metadata(&raw, &canonical);
        if name.is_empty() {
            continue;
        }
        out.push(RawSkill {
            hash: content_hash(&raw),
            origin: SkillOrigin {
                path: canonical,
                root: canonical_root.clone(),
                scope: spec.scope,
                harness: spec.harness,
                declared_name: name.clone(),
            },
            name,
            description,
            priority: priority_base + per_root as u64,
        });
        per_root += 1;
        *remaining -= 1;
    }
}

struct Candidate {
    record: SkillRecord,
    priority: u64,
}

/// Pure discovery: reads the filesystem but never writes it. Returns a
/// deterministic registry with deduplicated origins, project precedence and
/// HARU activation state applied.
pub fn discover_skills(options: &DiscoveryOptions) -> SkillRegistry {
    let mut raws: Vec<RawSkill> = Vec::new();
    let mut remaining = options.limits.max_total_files;
    let mut root_index = 0u64;

    if let Some(home) = &options.home {
        for spec in global_roots(home, &options.custom_global_dirs) {
            scan_root(
                &spec,
                root_index * 10_000,
                &options.limits,
                &mut remaining,
                &mut raws,
            );
            root_index += 1;
        }
    } else {
        for path in &options.custom_global_dirs {
            let spec = RootSpec {
                path: path.clone(),
                scope: SkillScope::Global,
                harness: SkillHarness::Custom,
            };
            scan_root(
                &spec,
                root_index * 10_000,
                &options.limits,
                &mut remaining,
                &mut raws,
            );
            root_index += 1;
        }
    }

    if let Some(project) = &options.project_dir {
        for spec in project_roots(project) {
            scan_root(
                &spec,
                1_000_000 + root_index * 10_000,
                &options.limits,
                &mut remaining,
                &mut raws,
            );
            root_index += 1;
        }
    }

    // Lowest precedence first so later inserts can win deterministically.
    raws.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.origin.path.cmp(&b.origin.path))
    });

    // Pass 1: deduplicate identical content under the same name, keeping every
    // source reference.
    let mut by_content: BTreeMap<(String, String), Candidate> = BTreeMap::new();
    for raw in raws {
        let key = (raw.name.clone(), raw.hash.clone());
        match by_content.get_mut(&key) {
            Some(existing) => {
                let scope = raw.origin.scope;
                if !existing
                    .record
                    .origins
                    .iter()
                    .any(|origin| origin.path == raw.origin.path)
                {
                    existing.record.origins.push(raw.origin);
                }
                if raw.priority > existing.priority {
                    existing.record.description = raw.description;
                    existing.record.scope = scope;
                    existing.priority = raw.priority;
                }
            }
            None => {
                let record = SkillRecord {
                    name: raw.name,
                    description: raw.description,
                    content_hash: raw.hash,
                    scope: raw.origin.scope,
                    origins: vec![raw.origin],
                    overridden: Vec::new(),
                    enabled: true,
                    pinned: false,
                };
                by_content.insert(
                    key,
                    Candidate {
                        record,
                        priority: raw.priority,
                    },
                );
            }
        }
    }

    // Pass 2: project beats global for the same name. Losers keep their source
    // references under `overridden`.
    let mut by_name: BTreeMap<String, Candidate> = BTreeMap::new();
    for candidate in by_content.into_values() {
        let name = candidate.record.name.clone();
        match by_name.get_mut(&name) {
            Some(existing) => {
                if candidate.priority > existing.priority {
                    let mut winner = candidate;
                    winner
                        .record
                        .overridden
                        .extend(existing.record.origins.drain(..));
                    winner
                        .record
                        .overridden
                        .extend(existing.record.overridden.drain(..));
                    *existing = winner;
                } else {
                    existing.record.overridden.extend(candidate.record.origins);
                    existing
                        .record
                        .overridden
                        .extend(candidate.record.overridden);
                }
            }
            None => {
                by_name.insert(name, candidate);
            }
        }
    }

    let mut skills: Vec<SkillRecord> = by_name
        .into_values()
        .map(|candidate| {
            let mut record = candidate.record;
            let state = options.state.state_for(&record.name);
            record.enabled = state.enabled;
            record.pinned = state.pinned;
            record
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    SkillRegistry { skills }
}

/// `~/.haru/skill-registry.json` for a given home directory.
pub fn registry_state_path(home: &Path) -> PathBuf {
    home.join(".haru").join(REGISTRY_FILE)
}

/// Read HARU's activation state. A missing or malformed file is treated as
/// empty defaults; discovery must never fail because of it.
pub fn load_registry_state(home: &Path) -> RegistryState {
    match std::fs::read_to_string(registry_state_path(home)) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => RegistryState::default(),
    }
}

/// Write HARU's activation state. Only `~/.haru` is created or written.
pub fn save_registry_state(home: &Path, state: &RegistryState) -> io::Result<()> {
    let path = registry_state_path(home);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(state)
        .map_err(|error| io::Error::new(io::ErrorKind::Other, error))?;
    std::fs::write(path, json)
}

/// Update one skill's state and persist it to HARU's registry file.
pub fn set_skill_state(
    home: &Path,
    name: &str,
    enabled: bool,
    pinned: bool,
) -> io::Result<RegistryState> {
    let mut state = load_registry_state(home);
    state.version = REGISTRY_VERSION;
    state
        .skills
        .insert(name.to_string(), SkillState { enabled, pinned });
    save_registry_state(home, &state)?;
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "haru_skill_registry_{}_{}_{}",
            tag,
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_skill(root: &Path, rel: &str, body: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn skill_md(name: &str, description: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n")
    }

    fn options(home: &Path, project: &Path) -> DiscoveryOptions {
        DiscoveryOptions::new(Some(home.to_path_buf()), Some(project.to_path_buf()))
    }

    #[test]
    fn global_roots_across_harnesses_are_discovered() {
        let home = temp_dir("home");
        let project = temp_dir("project");
        for (root, name) in [
            (".agents/skills", "from-agents"),
            (".haru/skills", "from-haru"),
            (".claude/skills", "from-claude"),
            (".config/opencode/skills", "from-opencode"),
            (".codex/skills", "from-codex"),
            (".pi/agent/skills", "from-pi"),
        ] {
            write_skill(
                &home,
                &format!("{root}/{name}/SKILL.md"),
                &skill_md(name, "global skill", "body"),
            );
        }

        let registry = discover_skills(&options(&home, &project));
        assert_eq!(registry.skills.len(), 6);
        for name in [
            "from-agents",
            "from-haru",
            "from-claude",
            "from-opencode",
            "from-codex",
            "from-pi",
        ] {
            let record = registry
                .get(name)
                .unwrap_or_else(|| panic!("{name} missing"));
            assert_eq!(record.scope, SkillScope::Global);
            assert_eq!(record.origins.len(), 1);
        }

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn missing_directories_are_ignored() {
        let home = temp_dir("empty_home");
        let project = temp_dir("empty_project");
        let registry = discover_skills(&options(&home, &project));
        assert!(registry.skills.is_empty());
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn duplicate_content_is_deduplicated_with_all_origins() {
        let home = temp_dir("dedupe_home");
        let project = temp_dir("dedupe_project");
        let content = skill_md("shared-skill", "same content", "same body");
        write_skill(&home, ".agents/skills/shared-skill/SKILL.md", &content);
        write_skill(&home, ".claude/skills/shared-skill/SKILL.md", &content);

        let registry = discover_skills(&options(&home, &project));
        assert_eq!(registry.skills.len(), 1);
        let record = registry.get("shared-skill").unwrap();
        assert_eq!(record.origins.len(), 2);
        let harnesses: Vec<&str> = record
            .origins
            .iter()
            .map(|origin| origin.harness.as_str())
            .collect();
        assert!(harnesses.contains(&"agents"));
        assert!(harnesses.contains(&"claude"));

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn project_skill_overrides_global_same_name() {
        let home = temp_dir("override_home");
        let project = temp_dir("override_project");
        write_skill(
            &home,
            ".haru/skills/review/SKILL.md",
            &skill_md("review", "global review", "global body"),
        );
        write_skill(
            &project,
            ".haru/skills/review/SKILL.md",
            &skill_md("review", "project review", "project body"),
        );

        let registry = discover_skills(&options(&home, &project));
        assert_eq!(registry.skills.len(), 1);
        let record = registry.get("review").unwrap();
        assert_eq!(record.scope, SkillScope::Project);
        assert_eq!(record.description, "project review");
        assert_eq!(record.winning_origin().scope, SkillScope::Project);
        assert_eq!(record.overridden.len(), 1);
        assert_eq!(record.overridden[0].scope, SkillScope::Global);

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn disabled_and_pinned_state_is_applied() {
        let home = temp_dir("state_home");
        let project = temp_dir("state_project");
        write_skill(
            &home,
            ".haru/skills/toggle/SKILL.md",
            &skill_md("toggle", "toggle me", "body"),
        );
        let mut state = RegistryState::default();
        state.skills.insert(
            "toggle".to_string(),
            SkillState {
                enabled: false,
                pinned: true,
            },
        );
        let registry = discover_skills(&options(&home, &project).with_state(state));
        let record = registry.get("toggle").unwrap();
        assert!(!record.enabled);
        assert!(record.pinned);
        assert_eq!(registry.enabled().count(), 0);
        assert_eq!(registry.disabled_count(), 1);

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn malformed_frontmatter_falls_back_to_directory_name() {
        let home = temp_dir("malformed_home");
        let project = temp_dir("malformed_project");
        write_skill(
            &home,
            ".haru/skills/fallback-name/SKILL.md",
            "---\nname: [unclosed\ndescription: broken\n---\n\nbody text\n",
        );

        let registry = discover_skills(&options(&home, &project));
        let record = registry.get("fallback-name").unwrap();
        assert_eq!(record.name, "fallback-name");
        assert!(!record.description.is_empty());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn oversized_files_are_skipped() {
        let home = temp_dir("oversized_home");
        let project = temp_dir("oversized_project");
        write_skill(
            &home,
            ".haru/skills/big/SKILL.md",
            &skill_md("big", "too big", &"x".repeat(4096)),
        );
        let mut options = options(&home, &project);
        options.limits.max_file_bytes = 256;
        let registry = discover_skills(&options);
        assert!(registry.skills.is_empty());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn total_file_limit_is_bounded() {
        let home = temp_dir("bounded_home");
        let project = temp_dir("bounded_project");
        for name in ["one", "two", "three"] {
            write_skill(
                &home,
                &format!(".haru/skills/{name}/SKILL.md"),
                &skill_md(name, "bounded", "body"),
            );
        }
        let mut options = options(&home, &project);
        options.limits.max_total_files = 2;
        let registry = discover_skills(&options);
        assert_eq!(registry.skills.len(), 2);

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn custom_global_dirs_are_scanned() {
        let home = temp_dir("custom_home");
        let project = temp_dir("custom_project");
        let custom = temp_dir("custom_skills");
        write_skill(
            &custom,
            "custom-skill/SKILL.md",
            &skill_md("custom-skill", "custom root", "body"),
        );

        let registry =
            discover_skills(&options(&home, &project).with_custom_dirs(vec![custom.clone()]));
        let record = registry.get("custom-skill").unwrap();
        assert_eq!(record.winning_origin().harness, SkillHarness::Custom);

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
        let _ = fs::remove_dir_all(&custom);
    }

    #[test]
    fn registry_state_roundtrip_stays_in_haru_home() {
        let home = temp_dir("registry_io");
        let state = set_skill_state(&home, "pinned-skill", true, true).unwrap();
        assert!(state.skills.contains_key("pinned-skill"));
        assert!(registry_state_path(&home).is_file());
        assert_eq!(
            load_registry_state(&home).state_for("pinned-skill"),
            SkillState {
                enabled: true,
                pinned: true
            }
        );
        // Only HARU's own directory is created.
        assert!(!home.join(".claude").exists());
        assert!(!home.join(".agents").exists());
        assert!(!home.join(".codex").exists());

        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn malformed_registry_state_falls_back_to_defaults() {
        let home = temp_dir("bad_registry");
        fs::create_dir_all(home.join(".haru")).unwrap();
        fs::write(registry_state_path(&home), "{ not json").unwrap();
        let state = load_registry_state(&home);
        assert!(state.skills.is_empty());
        assert_eq!(state.state_for("anything"), SkillState::default());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn home_resolution_prefers_platform_variables() {
        let windows = home_from_lookup(|name| match name {
            "USERPROFILE" => Some(OsString::from("C:\\Users\\test")),
            "HOME" => Some(OsString::from("/home/test")),
            _ => None,
        });
        assert_eq!(windows, Some(PathBuf::from("C:\\Users\\test")));

        let unix = home_from_lookup(|name| match name {
            "HOME" => Some(OsString::from("/home/test")),
            _ => None,
        });
        assert_eq!(unix, Some(PathBuf::from("/home/test")));

        let drive = home_from_lookup(|name| match name {
            "HOMEDRIVE" => Some(OsString::from("C:")),
            "HOMEPATH" => Some(OsString::from("\\Users\\drive")),
            _ => None,
        });
        let expected = PathBuf::from("C:").join("\\Users\\drive");
        assert_eq!(drive, Some(expected));

        assert_eq!(home_from_lookup(|_| None), None);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_ignored() {
        use std::os::unix::fs::symlink;
        let home = temp_dir("symlink_home");
        let project = temp_dir("symlink_project");
        let outside = temp_dir("symlink_outside");
        write_skill(
            &outside,
            "escaped/SKILL.md",
            &skill_md("escaped", "outside the root", "body"),
        );
        let root = home.join(".haru/skills");
        fs::create_dir_all(&root).unwrap();
        symlink(outside.join("escaped"), root.join("escaped")).unwrap();

        let registry = discover_skills(&options(&home, &project));
        assert!(registry.get("escaped").is_none());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
        let _ = fs::remove_dir_all(&outside);
    }

    #[cfg(windows)]
    #[test]
    fn symlink_escape_is_ignored() {
        use std::os::windows::fs::symlink_dir;
        let home = temp_dir("symlink_home");
        let project = temp_dir("symlink_project");
        let outside = temp_dir("symlink_outside");
        write_skill(
            &outside,
            "escaped/SKILL.md",
            &skill_md("escaped", "outside the root", "body"),
        );
        let root = home.join(".haru/skills");
        fs::create_dir_all(&root).unwrap();
        // Creating symlinks needs Developer Mode or elevation; when it is not
        // allowed there is no escape to test.
        if symlink_dir(outside.join("escaped"), root.join("escaped")).is_err() {
            let _ = fs::remove_dir_all(&home);
            let _ = fs::remove_dir_all(&project);
            let _ = fs::remove_dir_all(&outside);
            return;
        }

        let registry = discover_skills(&options(&home, &project));
        assert!(registry.get("escaped").is_none());

        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&project);
        let _ = fs::remove_dir_all(&outside);
    }
}
