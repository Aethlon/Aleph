//! On-disk instruction sources.
//!
//! The project layer is not only `AGENTS.md`. HARU reads:
//!
//! - `AGENTS.md` from the active directory up to the git root (and
//!   `.agents/AGENTS.md`), as L3 project rules;
//! - `~/.haru/AGENTS.md`, as L2 user preferences;
//! - `.haru/rules/*.md`, as L3 project rules, and `.haru/rules/<dir>/*.md`,
//!   as L4 directory-scoped rules;
//! - `DESIGN_SYSTEM.md` / `.agents/DESIGN_SYSTEM.md`, as L4 design rules.
//!
//! Reading is bounded and best-effort: a missing or unreadable file is not an
//! error, it just contributes no layer. Paths are normalized to `/` so the
//! layer ids (and therefore the hashes) are stable across platforms.

use std::path::{Path, PathBuf};

use super::layer::InstructionSource;

/// Same bound as the repo snapshot's instruction files.
pub const MAX_INSTRUCTION_FILE_CHARS: usize = 8 * 1024;

/// Files discovered for the project layers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectInstructionSources {
    /// `AGENTS.md` documents, nearest first.
    pub agents_md: Vec<PathBuf>,
    /// `~/.haru/AGENTS.md` when it exists.
    pub global_agents_md: Option<PathBuf>,
    /// `.haru/rules` documents, sorted.
    pub haru_rules: Vec<PathBuf>,
    /// Design-system documents, sorted.
    pub design_rules: Vec<PathBuf>,
}

/// Normalize a path for a stable layer id.
pub fn normalize_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Read one instruction file, bounded and lossy on purpose: invalid UTF-8 or
/// an oversized file must not break a run.
pub fn read_instruction_file(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    if raw.len() <= MAX_INSTRUCTION_FILE_CHARS {
        return Some(raw);
    }
    let mut end = MAX_INSTRUCTION_FILE_CHARS;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    Some(format!(
        "{}\n...[truncated at {MAX_INSTRUCTION_FILE_CHARS} chars]",
        &raw[..end]
    ))
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if path.is_file() && !paths.contains(&path) {
        paths.push(path);
    }
}

/// Discover the project instruction files for `dir`.
pub fn discover(dir: &str) -> ProjectInstructionSources {
    let root = PathBuf::from(dir.trim());
    let mut sources = ProjectInstructionSources::default();
    if dir.trim().is_empty() {
        return sources;
    }

    // Governance docs first, then AGENTS.md walk-up (cwd -> git root, max 6).
    push_unique(
        &mut sources.agents_md,
        root.join(".agents").join("AGENTS.md"),
    );
    let mut current = Some(root.as_path());
    let mut depth = 0;
    while let Some(path) = current {
        push_unique(&mut sources.agents_md, path.join("AGENTS.md"));
        if path.join(".git").exists() || depth > 6 {
            break;
        }
        depth += 1;
        current = path.parent();
    }

    // User-global rules are a preference, not a project rule.
    if let Some(home) = dirs::home_dir() {
        let path = home.join(".haru").join("AGENTS.md");
        if path.is_file() {
            sources.global_agents_md = Some(path);
        }
    }

    // `.haru/rules`, recursively, deterministic order.
    let rules_root = root.join(".haru").join("rules");
    if rules_root.is_dir() {
        for entry in walkdir::WalkDir::new(&rules_root)
            .sort_by_file_name()
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
        {
            let path = entry.into_path();
            let hidden = path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with('.'))
                .unwrap_or(false);
            if !hidden {
                sources.haru_rules.push(path);
            }
        }
    }

    // Design-system rules.
    for path in [
        root.join("DESIGN_SYSTEM.md"),
        root.join(".agents").join("DESIGN_SYSTEM.md"),
    ] {
        if path.is_file() && !sources.design_rules.contains(&path) {
            sources.design_rules.push(path);
        }
    }

    sources
}

/// Relative directory scope of a `.haru/rules` file: `project` for a file
/// directly under the rules root, otherwise the first directory component.
fn haru_rule_scope(rules_root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(rules_root).unwrap_or(path);
    let mut components = relative
        .parent()
        .into_iter()
        .flat_map(|parent| parent.components())
        .filter_map(|component| match component {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().to_string()),
            _ => None,
        });
    match components.next() {
        Some(first) => first,
        None => "project".to_string(),
    }
}

/// Load the project layers in a deterministic order: `AGENTS.md`, global
/// preferences, `.haru/rules`, design rules.
pub fn load(dir: &str) -> Vec<(InstructionSource, String)> {
    let sources = discover(dir);
    let mut layers = Vec::new();

    for path in &sources.agents_md {
        if let Some(text) = read_instruction_file(path) {
            layers.push((
                InstructionSource::ProjectRules {
                    path: normalize_path(path),
                },
                text,
            ));
        }
    }

    if let Some(path) = &sources.global_agents_md {
        if let Some(text) = read_instruction_file(path) {
            layers.push((
                InstructionSource::UserPreferences {
                    path: normalize_path(path),
                },
                text,
            ));
        }
    }

    let rules_root = Path::new(dir.trim()).join(".haru").join("rules");
    for path in &sources.haru_rules {
        if let Some(text) = read_instruction_file(path) {
            let scope = haru_rule_scope(&rules_root, path);
            let source = if scope == "project" {
                InstructionSource::HaruRules {
                    path: normalize_path(path),
                }
            } else {
                InstructionSource::ScopedRules {
                    path: normalize_path(path),
                    scope,
                }
            };
            layers.push((source, text));
        }
    }

    for path in &sources.design_rules {
        if let Some(text) = read_instruction_file(path) {
            layers.push((
                InstructionSource::DesignRules {
                    path: normalize_path(path),
                    scope: "design".to_string(),
                },
                text,
            ));
        }
    }

    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haru-ark-src-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_agents_haru_rules_and_design_files() {
        let dir = temp_dir("discover");
        std::fs::create_dir_all(dir.join(".haru").join("rules").join("backend")).unwrap();
        std::fs::create_dir_all(dir.join(".agents")).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "Project rules.").unwrap();
        std::fs::write(dir.join(".haru/rules/style.md"), "Style rules.").unwrap();
        std::fs::write(dir.join(".haru/rules/backend/rust.md"), "Rust rules.").unwrap();
        std::fs::write(dir.join("DESIGN_SYSTEM.md"), "Design rules.").unwrap();
        std::fs::write(dir.join(".agents/DESIGN_SYSTEM.md"), "Agent design rules.").unwrap();

        let dir_str = dir.to_string_lossy();
        let sources = discover(&dir_str);
        assert!(sources.agents_md.contains(&dir.join("AGENTS.md")));
        assert_eq!(sources.haru_rules.len(), 2);
        assert_eq!(sources.design_rules.len(), 2);

        let layers = load(&dir_str);
        let ids: Vec<String> = layers.iter().map(|(source, _)| source.id()).collect();
        let agents = ids
            .iter()
            .position(|id| id.starts_with("L3.project."))
            .unwrap();
        let style = ids.iter().position(|id| id.ends_with("style.md")).unwrap();
        let rust = ids.iter().position(|id| id.ends_with("rust.md")).unwrap();
        // AGENTS.md leads; both `.haru/rules` files follow in walk order.
        assert!(agents < style && agents < rust);
        let scoped = layers
            .iter()
            .find(|(source, _)| matches!(source, InstructionSource::ScopedRules { .. }))
            .expect("nested rule is scoped");
        if let (InstructionSource::ScopedRules { scope, .. }, text) = scoped {
            assert_eq!(scope, "backend");
            assert_eq!(text, "Rust rules.");
        }
        assert!(layers
            .iter()
            .any(|(source, _)| matches!(source, InstructionSource::DesignRules { scope, .. } if scope == "design")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_files_are_ignored_and_reads_are_bounded() {
        let dir = temp_dir("missing");
        let layers = load(&dir.to_string_lossy());
        assert!(layers
            .iter()
            .all(|(source, _)| !matches!(source, InstructionSource::ProjectRules { .. })));
        assert!(read_instruction_file(&dir.join("nope.md")).is_none());

        let path = dir.join("big.md");
        std::fs::write(&path, "é".repeat(MAX_INSTRUCTION_FILE_CHARS)).unwrap();
        let text = read_instruction_file(&path).unwrap();
        assert!(text.len() <= MAX_INSTRUCTION_FILE_CHARS + 64);
        assert!(text.contains("truncated"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
