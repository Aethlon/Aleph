//! Resolving a [`QualityScope`] to files, and classifying the impact.
//!
//! Everything here is bounded: a project scope walks at most
//! [`MAX_SCOPE_FILES`] source files and an explicit scope accepts at most the
//! same. Paths are project-relative with `/` separators so findings, the
//! baseline and test selection all speak one spelling.
//!
//! Changed files are the only scope that needs the outside world. The crate
//! never runs git: [`ChangedFilesProvider`] is implemented by the host, and
//! [`changed_paths_from_statuses`] is the shared path-resolution rule so the
//! host only has to hand over raw statuses.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::policy::QualityPolicy;
use super::QualityScope;

/// Cap on files one run may consider.
pub const MAX_SCOPE_FILES: usize = 5_000;

/// Directories never walked. Mirrors what an indexer ignores; a quality gate
/// that scans `node_modules` is a quality gate nobody waits for.
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".haru",
    ".hg",
    ".svn",
    ".next",
    ".nuxt",
    ".output",
    ".turbo",
    ".venv",
    ".vscode",
    "__pycache__",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "out",
    "ref",
    "target",
    "vendor",
    "venv",
];

/// Files the gate can reason about.
const SOURCE_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "css", "scss", "sass", "less", "py", "go",
    "toml", "json", "md", "txt",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    TypeScript,
    JavaScript,
    Css,
    Python,
    Go,
    Document,
    Other,
}

impl Language {
    pub fn is_code(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::TypeScript | Self::JavaScript | Self::Css | Self::Python | Self::Go
        )
    }

    pub fn is_script(self) -> bool {
        matches!(self, Self::TypeScript | Self::JavaScript)
    }
}

pub fn language_of(path: &str) -> Language {
    let extension = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "rs" => Language::Rust,
        "ts" | "tsx" | "mts" | "cts" => Language::TypeScript,
        "js" | "jsx" | "mjs" | "cjs" => Language::JavaScript,
        "css" | "scss" | "sass" | "less" => Language::Css,
        "py" => Language::Python,
        "go" => Language::Go,
        "md" | "mdx" | "txt" | "rst" | "adoc" => Language::Document,
        _ => Language::Other,
    }
}

/// Heuristic for "this file is a test": common directories and naming
/// conventions across Rust, TS/JS, Python and Go.
pub fn is_test_file(path: &str) -> bool {
    if !matches!(
        language_of(path),
        Language::Rust
            | Language::TypeScript
            | Language::JavaScript
            | Language::Python
            | Language::Go
    ) {
        return false;
    }
    let lowered = path.to_ascii_lowercase();
    let name = lowered.rsplit('/').next().unwrap_or("");
    let in_test_dir = lowered.split('/').any(|segment| {
        matches!(
            segment,
            "tests" | "test" | "__tests__" | "e2e" | "spec" | "specs" | "integration"
        )
    });
    let named = name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.starts_with("test_")
        || name.ends_with("_test.rs")
        || name.ends_with("tests.rs")
        || name == "tests.rs";
    in_test_dir || named
}

/// What one scope resolution produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeResolution {
    /// Project-relative, `/`-separated, sorted and deduplicated.
    pub files: Vec<String>,
    /// How the set was obtained, for the report's `scope` check.
    pub source: String,
    pub warnings: Vec<String>,
    pub truncated: bool,
}

/// Host-supplied working-tree status for [`QualityScope::ChangedFiles`].
///
/// Implementations call their VCS and return project-relative paths (either
/// slash is accepted; the crate normalises). The crate must stay usable from a
/// headless server with no git checkout, so there is no default that shells
/// out: a run without a provider treats the working tree as empty.
pub trait ChangedFilesProvider {
    fn changed_files(&self, project_dir: &Path) -> Vec<String>;
}

/// Turn a scope into the file list the checks run over.
pub fn resolve(
    project_dir: &Path,
    scope: &QualityScope,
    policy: &QualityPolicy,
) -> ScopeResolution {
    resolve_with(project_dir, scope, policy, None)
}

/// [`resolve`] with a host-provided working-tree reader.
pub fn resolve_with(
    project_dir: &Path,
    scope: &QualityScope,
    policy: &QualityPolicy,
    changed: Option<&dyn ChangedFilesProvider>,
) -> ScopeResolution {
    match scope {
        QualityScope::Project => {
            let (files, truncated) = walk_source_files(project_dir, MAX_SCOPE_FILES);
            ScopeResolution {
                files,
                source: "project walk".to_string(),
                warnings: Vec::new(),
                truncated,
            }
        }
        QualityScope::ChangedFiles => {
            if !policy.check_changed_scope {
                let (files, truncated) = walk_source_files(project_dir, MAX_SCOPE_FILES);
                return ScopeResolution {
                    files,
                    source: "project walk (check_changed_scope = false)".to_string(),
                    warnings: Vec::new(),
                    truncated,
                };
            }
            let files = match changed {
                Some(provider) => {
                    normalise_changed(project_dir, provider.changed_files(project_dir))
                }
                None => Vec::new(),
            };
            ScopeResolution {
                source: if files.is_empty() {
                    "working tree (clean or no VCS provider)".to_string()
                } else {
                    "working tree".to_string()
                },
                files,
                warnings: Vec::new(),
                truncated: false,
            }
        }
        QualityScope::Explicit { paths } => explicit_paths(project_dir, paths),
    }
}

/// Bound, normalise and existence-check paths a provider reported.
fn normalise_changed(project_dir: &Path, paths: Vec<String>) -> Vec<String> {
    let mut files = BTreeSet::new();
    for raw in paths.into_iter().take(MAX_SCOPE_FILES) {
        let raw = raw.replace('\\', "/");
        let candidate = Path::new(&raw);
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            continue;
        }
        let relative = if candidate.is_absolute() {
            match candidate.strip_prefix(project_dir) {
                Ok(rest) => rest.to_path_buf(),
                Err(_) => continue,
            }
        } else {
            candidate.to_path_buf()
        };
        if !project_dir.join(&relative).is_file() {
            continue;
        }
        if let Some(path) = normalise_relative(&relative) {
            files.insert(path);
        }
    }
    files.into_iter().collect()
}

/// Shared rule for turning VCS statuses into project-relative files.
///
/// `statuses` are `(path, dirty)` pairs in the VCS's spelling (usually
/// repository-root-relative); `repo_root` is the repository root when it
/// differs from `project_dir`. Only dirty, existing files inside the project
/// survive.
pub fn changed_paths_from_statuses(
    project_dir: &Path,
    statuses: impl IntoIterator<Item = (String, bool)>,
    repo_root: Option<&Path>,
) -> Vec<String> {
    let mut files = BTreeSet::new();
    for (path, dirty) in statuses {
        if !dirty {
            continue;
        }
        let direct = project_dir.join(&path);
        if direct.is_file() {
            if let Some(rel) = direct
                .strip_prefix(project_dir)
                .ok()
                .and_then(normalise_relative)
            {
                files.insert(rel);
            }
            continue;
        }
        // `git status` reports repository-root-relative paths even when the
        // pathspec narrowed to a subdirectory.
        if let Some(root) = repo_root {
            let absolute = root.join(&path);
            if absolute.is_file() {
                if let Some(rel) = absolute
                    .strip_prefix(project_dir)
                    .ok()
                    .and_then(normalise_relative)
                {
                    files.insert(rel);
                }
            }
        }
    }
    files.into_iter().collect()
}

fn explicit_paths(project_dir: &Path, paths: &[String]) -> ScopeResolution {
    let mut files = BTreeSet::new();
    let mut warnings = Vec::new();
    let mut truncated = false;
    for (index, raw) in paths.iter().enumerate() {
        if index >= MAX_SCOPE_FILES {
            truncated = true;
            warnings.push(format!(
                "explicit scope truncated at {MAX_SCOPE_FILES} paths"
            ));
            break;
        }
        let raw = raw.replace('\\', "/");
        let candidate = Path::new(&raw);
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            warnings.push(format!("`{raw}` escapes the project; ignored"));
            continue;
        }
        let relative: PathBuf = if candidate.is_absolute() {
            match candidate.strip_prefix(project_dir) {
                Ok(rest) => rest.to_path_buf(),
                Err(_) => {
                    warnings.push(format!("`{raw}` is outside the project; ignored"));
                    continue;
                }
            }
        } else {
            candidate.to_path_buf()
        };
        let absolute = project_dir.join(&relative);
        if !absolute.is_file() {
            warnings.push(format!("`{raw}` does not exist; ignored"));
            continue;
        }
        match normalise_relative(&relative) {
            Some(path) => {
                files.insert(path);
            }
            None => warnings.push(format!("`{raw}` could not be normalised; ignored")),
        }
    }
    ScopeResolution {
        files: files.into_iter().collect(),
        source: "explicit paths".to_string(),
        warnings,
        truncated,
    }
}

/// Walk source files under `root`, bounded and sorted.
pub fn walk_source_files(root: &Path, cap: usize) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        children.sort();
        for path in children {
            if out.len() >= cap {
                truncated = true;
                break;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let extension = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if !SOURCE_EXTENSIONS.contains(&extension.as_str()) {
                continue;
            }
            if let Some(rel) = path.strip_prefix(root).ok().and_then(normalise_relative) {
                out.push(rel);
            }
        }
        if truncated {
            break;
        }
    }
    out.sort();
    (out, truncated)
}

/// Project-relative `/` spelling, or `None` for a path that escapes.
pub fn normalise_relative(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Paths where a mistake is expensive: the gate raises verification depth for
/// them, and test selection escalates to the full suite at depth 4.
pub fn is_high_impact(path: &str) -> bool {
    if language_of(path) == Language::Document {
        return false;
    }
    let lowered = path.to_ascii_lowercase();
    let mut segments: Vec<&str> = lowered.split('/').collect();
    if let Some(last) = segments.last_mut() {
        if let Some((stem, _)) = last.rsplit_once('.') {
            *last = stem;
        }
    }
    const HIGH: &[&str] = &[
        "schema",
        "schemas",
        "migration",
        "migrations",
        "kernel",
        "runtime",
        "engine",
        "host",
        "permission",
        "permissions",
        "security",
        "auth",
        "router",
        "db",
        "protocol",
    ];
    if segments.iter().any(|s| HIGH.contains(s)) {
        return true;
    }
    matches!(
        lowered.rsplit('/').next().unwrap_or(""),
        "cargo.toml"
            | "cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "tsconfig.json"
            | "tauri.conf.json"
    ) || lowered.contains("vanta/service")
}

/// Verification depth 0-4 for a resolved file set.
///
/// * 0 - nothing to check.
/// * 1 - documentation/prose only.
/// * 2 - ordinary code change.
/// * 3 - many files, or a high-impact path.
/// * 4 - broad high-impact change (escalate to full-suite selection).
pub fn impact_depth(files: &[String]) -> u8 {
    if files.is_empty() {
        return 0;
    }
    if files
        .iter()
        .all(|file| language_of(file) == Language::Document)
    {
        return 1;
    }
    let high_impact = files.iter().filter(|file| is_high_impact(file)).count();
    if high_impact >= 3 || (high_impact >= 1 && files.len() > 25) {
        return 4;
    }
    if high_impact >= 1 || files.len() > 10 {
        return 3;
    }
    2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::TempProject;

    #[test]
    fn explicit_scope_rejects_escapes_and_missing_paths() {
        let project = TempProject::new("scope-explicit");
        project.file("src/a.rs", "fn a() {}\n");
        let resolution = explicit_paths(
            project.path(),
            &[
                "src/a.rs".to_string(),
                "../outside.rs".to_string(),
                "src/missing.rs".to_string(),
                "src\\a.rs".to_string(),
            ],
        );
        assert_eq!(resolution.files, vec!["src/a.rs".to_string()]);
        assert_eq!(resolution.warnings.len(), 2);
        assert!(!resolution.truncated);
    }

    #[test]
    fn project_walk_skips_heavy_directories_and_sorts() {
        let project = TempProject::new("scope-walk");
        project.file("src/b.ts", "export const b = 1;\n");
        project.file("src/a.rs", "fn a() {}\n");
        project.file("node_modules/dep/index.js", "module.exports = 1;\n");
        project.file("target/debug/junk.rs", "fn junk() {}\n");
        project.file("README.md", "# hi\n");

        let (files, truncated) = walk_source_files(project.path(), 100);
        assert_eq!(
            files,
            vec![
                "README.md".to_string(),
                "src/a.rs".to_string(),
                "src/b.ts".to_string()
            ]
        );
        assert!(!truncated);

        let (capped, truncated) = walk_source_files(project.path(), 2);
        assert_eq!(capped.len(), 2);
        assert!(truncated);
    }

    #[test]
    fn impact_depth_rises_from_docs_to_broad_high_impact() {
        assert_eq!(impact_depth(&[]), 0);
        assert_eq!(impact_depth(&["docs/a.md".to_string()]), 1);
        assert_eq!(
            impact_depth(&["src/a.rs".to_string(), "src/b.ts".to_string()]),
            2
        );
        assert_eq!(impact_depth(&["backend/src/db/schema.rs".to_string()]), 3);
        assert_eq!(
            impact_depth(&[
                "backend/src/db/schema.rs".to_string(),
                "backend/src/router/router.rs".to_string(),
                "backend/src/host.rs".to_string(),
            ]),
            4
        );
        let many: Vec<String> = (0..11).map(|i| format!("src/m{i}.rs")).collect();
        assert_eq!(impact_depth(&many), 3);
    }

    #[test]
    fn high_impact_paths_are_segment_based() {
        assert!(is_high_impact("backend/src/db/schema.rs"));
        assert!(is_high_impact("frontend/package.json"));
        assert!(!is_high_impact("src/authors.rs"));
        assert!(!is_high_impact("docs/auth.md"));
    }

    #[test]
    fn languages_classify_by_extension() {
        assert_eq!(language_of("a.rs"), Language::Rust);
        assert_eq!(language_of("a.tsx"), Language::TypeScript);
        assert_eq!(language_of("a.css"), Language::Css);
        assert_eq!(language_of("a.md"), Language::Document);
        assert!(!language_of("a.md").is_code());
    }

    #[test]
    fn statuses_resolve_against_project_and_repo_root() {
        let project = TempProject::new("scope-statuses");
        project.file("src/a.rs", "fn a() {}\n");
        project.file("src/clean.rs", "fn clean() {}\n");
        let repo = project.path().parent().expect("parent").to_path_buf();
        let statuses = vec![
            ("src/a.rs".to_string(), true),
            ("src/clean.rs".to_string(), false),
            ("missing.rs".to_string(), true),
        ];
        assert_eq!(
            changed_paths_from_statuses(project.path(), statuses, Some(&repo)),
            vec!["src/a.rs".to_string()]
        );

        // A repo-root-relative status still resolves when the project is a
        // subdirectory of the checkout.
        let nested = TempProject::new("scope-statuses-nested");
        nested.file("pkg/src/b.rs", "fn b() {}\n");
        let statuses = vec![("pkg/src/b.rs".to_string(), true)];
        assert_eq!(
            changed_paths_from_statuses(&nested.path().join("pkg"), statuses, Some(nested.path())),
            vec!["src/b.rs".to_string()]
        );
    }

    struct Fixed(Vec<String>);

    impl ChangedFilesProvider for Fixed {
        fn changed_files(&self, _project_dir: &Path) -> Vec<String> {
            self.0.clone()
        }
    }

    #[test]
    fn changed_scope_uses_the_provider_and_normalises() {
        let project = TempProject::new("scope-provider");
        project.file("src/a.rs", "fn a() {}\n");
        let provider = Fixed(vec![
            "src\\a.rs".to_string(),
            "src/missing.rs".to_string(),
            "../escape.rs".to_string(),
        ]);
        let resolution = resolve_with(
            project.path(),
            &QualityScope::ChangedFiles,
            &QualityPolicy::default(),
            Some(&provider),
        );
        assert_eq!(resolution.files, vec!["src/a.rs".to_string()]);
        assert_eq!(resolution.source, "working tree");

        let none = resolve(
            project.path(),
            &QualityScope::ChangedFiles,
            &QualityPolicy::default(),
        );
        assert!(none.files.is_empty());
        assert!(none.source.contains("no VCS provider"));
    }
}
