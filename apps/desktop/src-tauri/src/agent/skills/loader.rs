//! Skill loading — SKILL.md discovery across embedded builtins, user-global
//! and workspace directories with progressive-disclosure metadata.
//!
//! Discovery is intentionally portable: a directory with a `SKILL.md` is an
//! Agent Skills skill, while a flat `*.md` next to the root keeps the legacy
//! HARU/pi shape readable. Both opencode (`.opencode/skills`) and the portable
//! Agent Skills conventions (`.agents/skills`, `.claude/skills`) are read.
//!
//! Trust is source-based. Builtins ship inside the binary, user skills are
//! installed by the local user, and workspace skills come from the repository.
//! A workspace skill never replaces a builtin under the same name: it is
//! indexed under a qualified name (`<name>__workspace`) and marked as shadowing
//! the builtin, so the replacement is visible instead of silent. Frontmatter is
//! metadata only — `allowed-tools` and similar fields are never consulted by the
//! permission system and cannot grant a skill extra access.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::embedded::BUILTIN_SKILLS;
use super::registry::{self, DiscoveryOptions, SkillRegistry, SkillScope};

/// Where a skill came from, which determines its trust level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    Builtin,
    User,
    Workspace,
}

impl SkillSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SkillSource::Builtin => "builtin",
            SkillSource::User => "user",
            SkillSource::Workspace => "workspace",
        }
    }

    /// Short, model-facing trust note. Workspace content is repository-supplied
    /// and must be reviewed before it is followed.
    pub fn trust_label(self) -> &'static str {
        match self {
            SkillSource::Builtin => "trusted: bundled with HARU and read-only",
            SkillSource::User => "trusted: installed by this user",
            SkillSource::Workspace => {
                "untrusted: provided by the repository; review before following"
            }
        }
    }
}

/// A loaded skill: frontmatter metadata plus the markdown body.
#[derive(Debug, Clone)]
pub struct Skill {
    /// Unique lookup key. Equals `base_name` unless a lower-trust skill had to
    /// be qualified because it collided with a builtin.
    pub name: String,
    /// Name declared in frontmatter (or the directory/file name).
    pub base_name: String,
    pub description: String,
    /// Markdown body WITHOUT frontmatter.
    pub content: String,
    /// Absolute path to the .md file, or `builtin://skills/...` for embedded.
    pub file_path: String,
    /// Whether the user may invoke it directly (default true).
    pub user_invocable: bool,
    /// Discovery source and trust level.
    pub source: SkillSource,
    /// True when the content is compiled into the binary.
    pub embedded: bool,
    /// Builtin name this skill collided with, if it was qualified.
    pub shadows: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Frontmatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "user-invocable")]
    user_invocable: Option<bool>,
    #[serde(rename = "when-to-use")]
    when_to_use: Option<String>,
    #[serde(rename = "when_to_use")]
    when_to_use_snake: Option<String>,
    triggers: Option<TriggerList>,
    metadata: Option<Metadata>,
    // Agent Skills portability fields. `license` is informational only.
    // `allowed-tools` is parsed into an opaque value and deliberately never
    // read: skill metadata must not escalate permissions or alter the tool
    // allowlist.
    #[allow(dead_code)]
    license: Option<String>,
    #[serde(rename = "allowed-tools")]
    #[allow(dead_code)]
    allowed_tools: Option<serde_yaml::Value>,
}

#[derive(Debug, Default, Deserialize)]
struct Metadata {
    triggers: Option<TriggerList>,
    #[serde(rename = "when-to-use")]
    when_to_use: Option<String>,
    #[serde(rename = "when_to_use")]
    when_to_use_snake: Option<String>,
}

/// Portable frontmatter may spell triggers as one comma-separated string or as
/// a list. Accept both.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum TriggerList {
    One(String),
    Many(Vec<String>),
}

impl TriggerList {
    fn into_vec(self) -> Vec<String> {
        match self {
            TriggerList::One(value) => value
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect(),
            TriggerList::Many(values) => values
                .into_iter()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect(),
        }
    }
}

/// Absolute path to the bundled skill library on a development checkout.
///
/// The installed app no longer depends on this path; it exists so tooling and
/// tests can inspect the source files that are embedded by `embedded.rs`.
pub fn builtin_skills_dir() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("skills")
        .to_string_lossy()
        .to_string()
}

fn legacy_user_skill_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".haru").join("skills"),
        // Portable Agent Skills location shared with other agent tools.
        home.join(".agents").join("skills"),
    ]
}

/// Workspace roots, in discovery order. Later roots win on a duplicate name
/// among equal-trust (workspace) skills. `.opencode/skills` is the opencode
/// convention; `.agents/skills` and `.claude/skills` are the portable Agent
/// Skills locations; `.haru/skills` is HARU's own.
fn project_skill_dirs(dir: &str) -> Vec<PathBuf> {
    let root = Path::new(dir);
    [
        ".haru/skills",
        ".agents/skills",
        ".opencode/skills",
        ".claude/skills",
    ]
    .iter()
    .map(|relative| root.join(relative))
    .collect()
}

/// Discover skill files under a root: every `*.md` directly in it, plus every
/// nested `**/SKILL.md`. Hidden directories and node_modules are skipped.
#[cfg(test)]
fn discover_skills(root: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();

    if let Ok(entries) = std::fs::read_dir(root) {
        let mut direct: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .map(|e| e.eq_ignore_ascii_case("md"))
                        .unwrap_or(false)
            })
            .collect();
        direct.sort();
        files.extend(direct);
    }

    for entry in walkdir::WalkDir::new(root)
        .min_depth(2)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_skippable_dir(e.file_name()))
        .flatten()
    {
        if entry.file_type().is_file() && entry.file_name().eq_ignore_ascii_case("SKILL.md") {
            files.push(entry.into_path());
        }
    }

    files.sort();
    files
}

#[cfg(test)]
fn is_skippable_dir(name: &std::ffi::OsStr) -> bool {
    let n = name.to_string_lossy().to_lowercase();
    n.starts_with('.') || n == "node_modules"
}

/// Split `---\n...\n---` frontmatter off the file content. Returns the parsed
/// frontmatter (None when absent or unparseable) and the markdown body.
fn split_frontmatter(content: &str) -> (Option<Frontmatter>, String) {
    let content = content.trim_start_matches('\u{feff}');
    let mut lines = content.lines();
    let Some(first) = lines.next() else {
        return (None, content.to_string());
    };
    if first.trim() != "---" {
        return (None, content.to_string());
    }

    let mut yaml_lines: Vec<&str> = Vec::new();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut in_body = false;
    for line in lines {
        if !in_body {
            if line.trim() == "---" {
                in_body = true;
            } else {
                yaml_lines.push(line);
            }
        } else {
            body_lines.push(line);
        }
    }
    if !in_body {
        // Unclosed frontmatter — treat the whole file as body.
        return (None, content.to_string());
    }

    let fm = serde_yaml::from_str(&yaml_lines.join("\n")).ok();
    (fm, body_lines.join("\n").trim().to_string())
}

fn skill_name(fm: &Option<Frontmatter>, path: &Path) -> String {
    if let Some(name) = fm.as_ref().and_then(|f| f.name.as_ref()) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let is_nested_skill = path
        .file_name()
        .map(|n| n.eq_ignore_ascii_case("SKILL.md"))
        .unwrap_or(false)
        && path.parent().map(|p| p != Path::new("")).unwrap_or(false);
    if is_nested_skill {
        if let Some(parent) = path.parent().and_then(|p| p.file_name()) {
            return parent.to_string_lossy().to_string();
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

const DESCRIPTION_MAX: usize = 400;

fn truncate_to(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max <= 3 {
        return s.chars().take(max).collect();
    }
    let keep = max - 3;
    let truncated: String = s.chars().take(keep).collect();
    format!("{}...", truncated.trim_end())
}

/// Compose the index description from the portable fields. Trigger phrases are
/// preserved instead of being cut off at a short fixed width, because they are
/// what makes the model load the skill at the right moment. When the base
/// description is long, it gives up characters first so `When:`/`Triggers:`
/// still reach the index.
fn skill_description(fm: &Option<Frontmatter>, body: &str, name: &str) -> String {
    let base = fm
        .as_ref()
        .and_then(|f| f.description.as_ref())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let first_line = body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'));
            match first_line {
                Some(line) => line.to_string(),
                None => format!("Instructions for the {} skill.", name),
            }
        });

    let mut extras: Vec<String> = Vec::new();
    if let Some(when) = fm
        .as_ref()
        .and_then(|f| f.when_to_use.as_ref().or(f.when_to_use_snake.as_ref()))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        extras.push(format!("When: {when}"));
    }

    let mut triggers: Vec<String> = Vec::new();
    if let Some(list) = fm.as_ref().and_then(|f| f.triggers.clone()) {
        triggers.extend(list.into_vec());
    }
    if let Some(metadata) = fm.as_ref().and_then(|f| f.metadata.as_ref()) {
        if let Some(list) = metadata.triggers.clone() {
            triggers.extend(list.into_vec());
        }
        if let Some(when) = metadata
            .when_to_use
            .as_ref()
            .or(metadata.when_to_use_snake.as_ref())
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
        {
            if !extras.iter().any(|part| part.contains(when)) {
                extras.push(format!("When: {when}"));
            }
        }
    }
    triggers.sort();
    triggers.dedup();
    if !triggers.is_empty() {
        extras.push(format!("Triggers: {}", triggers.join(", ")));
    }

    if extras.is_empty() {
        return truncate_to(&base, DESCRIPTION_MAX);
    }

    let extras_text = truncate_to(&extras.join(" "), DESCRIPTION_MAX);
    let budget = DESCRIPTION_MAX.saturating_sub(extras_text.chars().count() + 1);
    if budget < 4 {
        return extras_text;
    }
    let base_text = truncate_to(&base, budget);
    truncate_to(&format!("{base_text} {extras_text}"), DESCRIPTION_MAX)
}

/// Portable metadata shared with the cross-harness registry: the declared (or
/// directory-derived) name, the index description, and the markdown body.
pub(crate) fn portable_metadata(raw: &str, path: &Path) -> (String, String, String) {
    let (fm, body) = split_frontmatter(raw);
    let name = skill_name(&fm, path);
    let description = skill_description(&fm, &body, &name);
    (name, description, body)
}

fn parse_skill(raw: &str, path: &Path, file_path: String, source: SkillSource) -> Option<Skill> {
    let (fm, body) = split_frontmatter(raw);
    let base_name = skill_name(&fm, path);
    if base_name.is_empty() {
        return None;
    }
    let description = skill_description(&fm, &body, &base_name);
    let user_invocable = fm.as_ref().and_then(|f| f.user_invocable).unwrap_or(true);
    Some(Skill {
        name: base_name.clone(),
        base_name,
        description,
        content: body,
        file_path,
        user_invocable,
        source,
        embedded: source == SkillSource::Builtin,
        shadows: None,
    })
}

fn embedded_skills() -> Vec<Skill> {
    BUILTIN_SKILLS
        .iter()
        .filter_map(|entry| {
            let display = format!("builtin://skills/{}", entry.rel_path);
            parse_skill(
                entry.raw,
                Path::new(&display),
                display.clone(),
                SkillSource::Builtin,
            )
        })
        .collect()
}

fn load_skill_file(path: &Path, source: SkillSource) -> Option<Skill> {
    let raw = std::fs::read_to_string(path).ok()?;
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let display = abs.to_string_lossy().to_string();
    parse_skill(&raw, &abs, display, source)
}

/// True when `incoming` must not replace `existing` silently.
fn must_qualify(existing: SkillSource, incoming: SkillSource) -> bool {
    matches!(
        (incoming, existing),
        (SkillSource::User, SkillSource::Builtin)
            | (SkillSource::Workspace, SkillSource::Builtin)
            | (SkillSource::Workspace, SkillSource::User)
    )
}

/// Insert one skill. Builtins are indexed first and own their canonical name,
/// so a lower-trust skill that collides is qualified rather than replacing it.
fn insert_skill(by_name: &mut HashMap<String, Skill>, mut skill: Skill) {
    if skill.source != SkillSource::Builtin {
        if let Some(existing) = by_name.get(&skill.base_name) {
            if must_qualify(existing.source, skill.source) {
                let mut candidate = format!("{}__{}", skill.base_name, skill.source.as_str());
                let mut suffix = 2;
                while by_name.contains_key(&candidate) {
                    candidate =
                        format!("{}__{}-{}", skill.base_name, skill.source.as_str(), suffix);
                    suffix += 1;
                }
                skill.name = candidate;
                skill.shadows = Some(skill.base_name.clone());
                by_name.insert(skill.name.clone(), skill);
                return;
            }
        }
    }

    // Same-trust roots keep the established "later wins" behavior. Builtins are
    // inserted first; when a later skill collides with one, the branch above
    // qualifies it, so this insert never replaces a builtin.
    by_name.insert(skill.base_name.clone(), skill);
}

#[cfg(test)]
fn ingest_roots(
    roots: &[PathBuf],
    source: SkillSource,
    by_name: &mut HashMap<String, Skill>,
    seen: &mut HashSet<PathBuf>,
) {
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for path in discover_skills(root) {
            if let Ok(canonical) = path.canonicalize() {
                if !seen.insert(canonical) {
                    continue;
                }
            }
            if let Some(skill) = load_skill_file(&path, source) {
                insert_skill(by_name, skill);
            }
        }
    }
}

#[cfg(test)]
fn assemble_skills(user_roots: &[PathBuf], workspace_roots: &[PathBuf]) -> Vec<Skill> {
    let mut by_name: HashMap<String, Skill> = HashMap::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for skill in embedded_skills() {
        insert_skill(&mut by_name, skill);
    }
    ingest_roots(user_roots, SkillSource::User, &mut by_name, &mut seen);
    ingest_roots(
        workspace_roots,
        SkillSource::Workspace,
        &mut by_name,
        &mut seen,
    );

    let mut skills: Vec<Skill> = by_name.into_values().collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// Load all skills with builtin < user < workspace precedence, except that a
/// workspace or user skill never silently replaces a builtin. Sorted by name.
pub fn load_all_skills(dir: &str) -> Vec<Skill> {
    load_all_skills_in(dir, None)
}

/// Load skills for a project, or for its worktree checkout when the run is
/// isolated.
///
/// A worktree is the checkout the tools actually write to, so its project
/// skills are the ones that apply to the run. Indexing the project root instead
/// would advertise skills the checkout does not contain (and the `skill` tool,
/// which also runs against the checkout, could not load). Builtins and user
/// skills still come from their normal sources.
pub fn load_all_skills_in(dir: &str, worktree: Option<&str>) -> Vec<Skill> {
    load_all_skills_with(dir, worktree, registry::home_dir(), custom_skill_dirs())
}

/// Extra global roots from HARU config (`skill_dirs`, separated by `;` or
/// newlines). Windows drive letters make `:` unusable as a separator.
fn custom_skill_dirs() -> Vec<PathBuf> {
    crate::config::load()
        .skill_dirs
        .as_deref()
        .map(|value| {
            value
                .split([';', '\n'])
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Testable form of [`load_all_skills_in`]: the caller supplies home and custom
/// roots so tests never touch the real user's skill directories.
pub(crate) fn load_all_skills_with(
    dir: &str,
    worktree: Option<&str>,
    home: Option<PathBuf>,
    custom_dirs: Vec<PathBuf>,
) -> Vec<Skill> {
    let checkout = worktree.filter(|value| !value.is_empty()).unwrap_or(dir);
    let registry = discover_registry(checkout, home.clone(), custom_dirs);

    let mut by_name: HashMap<String, Skill> = HashMap::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for skill in embedded_skills() {
        insert_skill(&mut by_name, skill);
    }
    for record in registry.enabled() {
        if let Some(skill) = skill_from_record(record) {
            if let Ok(canonical) = record.winning_origin().path.canonicalize() {
                seen.insert(canonical);
            }
            insert_skill(&mut by_name, skill);
        }
    }

    // Legacy flat `*.md` skills at the root of a skills directory keep working;
    // the registry only understands the standard `SKILL.md` layout.
    let legacy_user_roots: Vec<PathBuf> = home
        .as_deref()
        .map(legacy_user_skill_dirs)
        .unwrap_or_default();
    ingest_legacy_flat_roots(
        &legacy_user_roots,
        SkillSource::User,
        &mut by_name,
        &mut seen,
    );
    ingest_legacy_flat_roots(
        &project_skill_dirs(checkout),
        SkillSource::Workspace,
        &mut by_name,
        &mut seen,
    );

    let mut skills: Vec<Skill> = by_name.into_values().collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

fn discover_registry(
    project: &str,
    home: Option<PathBuf>,
    custom_dirs: Vec<PathBuf>,
) -> SkillRegistry {
    let state = home
        .as_deref()
        .map(registry::load_registry_state)
        .unwrap_or_default();
    let options = DiscoveryOptions {
        home,
        project_dir: Some(PathBuf::from(project)),
        custom_global_dirs: custom_dirs,
        state,
        limits: registry::DiscoveryLimits::default(),
    };
    registry::discover_skills(&options)
}

fn skill_from_record(record: &registry::SkillRecord) -> Option<Skill> {
    let origin = record.winning_origin();
    let raw = std::fs::read_to_string(&origin.path).ok()?;
    let source = match origin.scope {
        SkillScope::Project => SkillSource::Workspace,
        SkillScope::Global => SkillSource::User,
    };
    let mut skill = parse_skill(
        &raw,
        &origin.path,
        origin.path.to_string_lossy().to_string(),
        source,
    )?;
    // The registry resolved dedupe and precedence; its name is authoritative.
    skill.name = record.name.clone();
    skill.base_name = record.name.clone();
    Some(skill)
}

fn ingest_legacy_flat_roots(
    roots: &[PathBuf],
    source: SkillSource,
    by_name: &mut HashMap<String, Skill>,
    seen: &mut HashSet<PathBuf>,
) {
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .map(|ext| ext.eq_ignore_ascii_case("md"))
                        .unwrap_or(false)
                    && !path
                        .file_name()
                        .map(|name| name.eq_ignore_ascii_case("SKILL.md"))
                        .unwrap_or(false)
            })
            .collect();
        files.sort();
        for path in files {
            if let Ok(canonical) = path.canonicalize() {
                if !seen.insert(canonical) {
                    continue;
                }
            }
            if let Some(skill) = load_skill_file(&path, source) {
                insert_skill(by_name, skill);
            }
        }
    }
}

/// Look up a single skill by name (case-insensitive). An exact unique name wins;
/// otherwise the canonical `base_name` is matched, which prefers a builtin over
/// its qualified workspace copy.
pub fn load_skill_by_name(dir: &str, name: &str) -> Option<Skill> {
    let skills = load_all_skills(dir);
    skills
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            skills
                .iter()
                .find(|s| s.base_name.eq_ignore_ascii_case(name))
        })
        .cloned()
}

/// Search the full catalog, including skills omitted from the advertised index.
///
/// This is the on-demand discovery path behind `skill({ "query": ... })`: it
/// matches names and descriptions (which include trigger phrases), returns
/// metadata-only [`Skill`] values, caps the result set, and keeps workspace
/// results marked with their untrusted source. Deterministic: higher match
/// count first, then name.
pub fn search_skills(dir: &str, query: &str) -> Vec<Skill> {
    search_skills_with_home(dir, query, registry::home_dir())
}

fn search_skills_with_home(dir: &str, query: &str, home: Option<PathBuf>) -> Vec<Skill> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .map(|word| word.to_lowercase())
        .filter(|word| word.chars().count() >= 2)
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(i32, Skill)> = load_all_skills_with(dir, None, home, Vec::new())
        .into_iter()
        .filter_map(|skill| {
            let haystack =
                format!("{} {} {}", skill.name, skill.base_name, skill.description).to_lowercase();
            let matched = terms
                .iter()
                .filter(|term| haystack.contains(term.as_str()))
                .count();
            if matched == 0 {
                return None;
            }
            let source_bonus = match skill.source {
                SkillSource::Workspace => 20,
                SkillSource::User => 5,
                SkillSource::Builtin => 0,
            };
            Some(((matched as i32 * 100) + source_bonus, skill))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored
        .into_iter()
        .take(20)
        .map(|(_, skill)| skill)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::skills::embedded::BUILTIN_SKILLS;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "haru_skills_{}_{}_{}",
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

    #[test]
    fn embedded_builtins_are_always_available() {
        let skills = embedded_skills();
        assert!(skills.len() >= 16, "expected the full builtin library");
        for required in ["code-review", "debugging", "pr-review", "bug-hunter"] {
            assert!(
                skills.iter().any(|skill| skill.base_name == required),
                "missing embedded builtin {required}"
            );
        }
        for skill in &skills {
            assert_eq!(skill.source, SkillSource::Builtin);
            assert!(skill.embedded);
            assert!(skill.file_path.starts_with("builtin://skills/"));
            assert!(
                !skill.content.trim().is_empty(),
                "{} has empty body",
                skill.name
            );
            assert!(
                !skill.description.trim().is_empty(),
                "{} has empty description",
                skill.name
            );
        }
    }

    /// Release asset check: every shipped markdown file must have been compiled
    /// into the binary, otherwise a clean desktop install would lose it.
    #[test]
    fn every_bundled_skill_file_is_embedded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/skills");
        let mut checked = 0;
        for entry in walkdir::WalkDir::new(&root)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            if !entry
                .path()
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("md"))
                .unwrap_or(false)
            {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            assert!(
                BUILTIN_SKILLS.iter().any(|skill| skill.rel_path == rel),
                "resources/skills/{rel} is not embedded; add it to embedded.rs"
            );
            checked += 1;
        }
        assert!(checked >= 16, "expected to check the bundled skill library");
    }

    #[test]
    fn portable_fixture_keeps_description_triggers() {
        let portable = include_str!("../../../tests/fixtures/skills/portable-skill/SKILL.md");
        let root = temp_dir("portable");
        write_skill(&root, ".agents/skills/portable-review/SKILL.md", portable);

        let skills = assemble_skills(&[], &project_skill_dirs(root.to_str().unwrap()));
        let skill = skills
            .iter()
            .find(|skill| skill.base_name == "portable-review")
            .expect("portable skill should load from .agents/skills");

        assert_eq!(skill.source, SkillSource::Workspace);
        assert_eq!(skill.source.as_str(), "workspace");
        assert!(skill.source.trust_label().contains("untrusted"));
        assert!(skill.user_invocable);
        assert!(skill.description.contains("pull request"));
        assert!(skill.description.contains("Triggers:"));
        assert!(skill.content.contains("report findings with"));
        // `allowed-tools` is portable metadata, never a permission grant and
        // never part of the prompt description.
        assert!(!skill.description.contains("allowed-tools"));
        assert!(!skill.description.contains("Bash"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_skill_cannot_silently_replace_builtin() {
        let root = temp_dir("shadow");
        write_skill(
            &root,
            ".agents/skills/code-review/SKILL.md",
            "---\nname: code-review\ndescription: Workspace replacement.\n---\n\n# workspace override\n",
        );

        let skills = assemble_skills(&[], &project_skill_dirs(root.to_str().unwrap()));
        let builtin = skills
            .iter()
            .find(|skill| skill.name == "code-review")
            .expect("builtin keeps the canonical name");
        assert_eq!(builtin.source, SkillSource::Builtin);
        assert!(
            builtin
                .content
                .contains("Reviews changes against a fixed checklist"),
            "the builtin body must survive a workspace collision"
        );

        let qualified = skills
            .iter()
            .find(|skill| skill.name == "code-review__workspace")
            .expect("workspace copy is indexed under a qualified name");
        assert_eq!(qualified.source, SkillSource::Workspace);
        assert_eq!(qualified.shadows.as_deref(), Some("code-review"));
        assert!(qualified.content.contains("workspace override"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn worktree_run_indexes_checkout_not_project_root() {
        let root = temp_dir("worktree_root");
        let worktree = temp_dir("worktree_checkout");
        write_skill(
            &root,
            ".agents/skills/root-only/SKILL.md",
            "---\nname: root-only\ndescription: Root checkout skill.\n---\n\nroot body\n",
        );
        write_skill(
            &worktree,
            ".agents/skills/worktree-only/SKILL.md",
            "---\nname: worktree-only\ndescription: Worktree checkout skill.\n---\n\nworktree body\n",
        );
        write_skill(
            &root,
            ".agents/skills/shared-check/SKILL.md",
            "---\nname: shared-check\ndescription: Shared root copy.\n---\n\nroot copy\n",
        );
        write_skill(
            &worktree,
            ".agents/skills/shared-check/SKILL.md",
            "---\nname: shared-check\ndescription: Shared worktree copy.\n---\n\nworktree copy\n",
        );

        let empty_home = temp_dir("worktree_home");
        let skills = load_all_skills_with(
            root.to_str().unwrap(),
            Some(worktree.to_str().unwrap()),
            Some(empty_home.clone()),
            Vec::new(),
        );
        assert!(skills.iter().any(|skill| skill.name == "worktree-only"));
        assert!(
            !skills.iter().any(|skill| skill.name == "root-only"),
            "an isolated run must not advertise project-root-only skills"
        );

        let shared = skills
            .iter()
            .find(|skill| skill.name == "shared-check")
            .expect("shared skill comes from the checkout");
        assert_eq!(shared.content, "worktree copy");

        let project_skills = load_all_skills_with(
            root.to_str().unwrap(),
            None,
            Some(empty_home.clone()),
            Vec::new(),
        );
        assert!(project_skills.iter().any(|skill| skill.name == "root-only"));
        assert!(!project_skills
            .iter()
            .any(|skill| skill.name == "worktree-only"));

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&worktree);
        let _ = fs::remove_dir_all(&empty_home);
    }

    #[test]
    fn legacy_flat_files_and_opencode_roots_still_load() {
        let root = temp_dir("legacy");
        write_skill(
            &root,
            ".haru/skills/legacy-flat.md",
            "---\nname: legacy-flat\ndescription: Legacy flat markdown.\n---\n\nlegacy body\n",
        );
        write_skill(
            &root,
            ".opencode/skills/opencode-compat/SKILL.md",
            "---\nname: opencode-compat\ndescription: OpenCode directory skill.\n---\n\nopencode body\n",
        );

        let skills = assemble_skills(&[], &project_skill_dirs(root.to_str().unwrap()));
        assert!(skills.iter().any(|skill| skill.name == "legacy-flat"));
        assert!(skills.iter().any(|skill| skill.name == "opencode-compat"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn user_skill_collision_is_qualified_not_destructive() {
        let user = temp_dir("user_collision");
        write_skill(
            &user,
            "code-review.md",
            "---\nname: code-review\ndescription: User copy.\n---\n\nuser body\n",
        );

        let skills = assemble_skills(&[user.clone()], &[]);
        assert!(skills
            .iter()
            .any(|skill| skill.name == "code-review" && skill.source == SkillSource::Builtin));
        let qualified = skills
            .iter()
            .find(|skill| skill.name == "code-review__user")
            .expect("user copy is qualified");
        assert_eq!(qualified.shadows.as_deref(), Some("code-review"));

        let _ = fs::remove_dir_all(&user);
    }

    #[test]
    fn workspace_skill_does_not_replace_user_skill() {
        let user = temp_dir("user_root");
        write_skill(
            &user,
            "shared-note.md",
            "---\nname: shared-note\ndescription: User copy.\n---\n\nuser body\n",
        );
        let project = temp_dir("project_ws");
        write_skill(
            &project,
            ".agents/skills/shared-note/SKILL.md",
            "---\nname: shared-note\ndescription: Workspace copy.\n---\n\nworkspace body\n",
        );

        let skills = assemble_skills(
            &[user.clone()],
            &project_skill_dirs(project.to_str().unwrap()),
        );
        let canonical = skills
            .iter()
            .find(|skill| skill.name == "shared-note")
            .expect("user skill keeps the canonical name");
        assert_eq!(canonical.source, SkillSource::User);
        assert_eq!(canonical.content, "user body");

        let qualified = skills
            .iter()
            .find(|skill| skill.name == "shared-note__workspace")
            .expect("workspace copy is qualified");
        assert_eq!(qualified.shadows.as_deref(), Some("shared-note"));
        assert_eq!(qualified.content, "workspace body");

        let _ = fs::remove_dir_all(&user);
        let _ = fs::remove_dir_all(&project);
    }

    #[test]
    fn search_finds_omitted_workspace_skill_on_demand() {
        let root = temp_dir("search");
        write_skill(
            &root,
            ".agents/skills/haru-selftest-quarantine-xyz/SKILL.md",
            "---\nname: haru-selftest-quarantine-xyz\ndescription: Use when testing on-demand discovery. Triggers: quarantine, selftest.\n---\n\nsearch body\n",
        );

        let empty_home = temp_dir("search_home");
        let results = search_skills_with_home(
            root.to_str().unwrap(),
            "haru-selftest-quarantine-xyz",
            Some(empty_home.clone()),
        );
        let found = results
            .iter()
            .find(|skill| skill.base_name == "haru-selftest-quarantine-xyz")
            .expect("omitted workspace skill is discoverable on demand");
        assert_eq!(found.source, SkillSource::Workspace);
        assert!(found.source.trust_label().contains("untrusted"));
        assert!(search_skills_with_home(
            root.to_str().unwrap(),
            "zzzzqqqqqq",
            Some(empty_home.clone())
        )
        .is_empty());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&empty_home);
    }

    #[test]
    fn long_descriptions_keep_triggers_within_release_cap() {
        let root = temp_dir("long_description");
        let long = "x".repeat(500);
        write_skill(
            &root,
            ".agents/skills/long-skill/SKILL.md",
            &format!(
                "---\nname: long-skill\ndescription: {long}\ntriggers: [alpha trigger, beta trigger]\n---\n\nbody\n"
            ),
        );

        let skills = assemble_skills(&[], &project_skill_dirs(root.to_str().unwrap()));
        let skill = skills
            .iter()
            .find(|skill| skill.name == "long-skill")
            .expect("long skill loads");
        assert!(skill.description.chars().count() <= 400);
        assert!(skill.description.contains("..."));
        assert!(skill
            .description
            .contains("Triggers: alpha trigger, beta trigger"));

        let _ = fs::remove_dir_all(&root);
    }
}
