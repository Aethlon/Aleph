//! Dependency cycles and forbidden module boundaries, from a bounded import
//! scan of the changed files and what they reach.
//!
//! This is intentionally a scan, not a compiler: it resolves `crate::`/`super::`
//! Rust imports and relative TS/JS specifiers to project files, follows the
//! closure from the changed set, and runs SCC detection on the file graph. A
//! false negative (an import form it does not understand) is cheaper than a
//! false positive, and every cap it hits is reported as `truncated`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};

use super::policy::QualityPolicy;
use super::scope::{language_of, Language};
use super::{QualityFinding, QualityLevel};

/// Files one scan may visit.
pub const MAX_GRAPH_FILES: usize = 2_000;
/// Edges one scan may record.
pub const MAX_EDGES: usize = 20_000;
/// Imports one file may contribute.
pub const MAX_IMPORTS_PER_FILE: usize = 500;
/// Bytes of one file the scanner reads.
pub const MAX_FILE_BYTES: usize = 512 * 1024;
/// Lines of one file the import extractors inspect.
const MAX_LINES: usize = 40_000;

#[derive(Debug, Clone, Default)]
pub struct BoundaryScan {
    pub findings: Vec<QualityFinding>,
    pub files_scanned: usize,
    pub edges: usize,
    pub truncated: bool,
}

/// Scan `changed` and their transitive imports for new cycles and boundary
/// violations.
pub fn scan(project_dir: &Path, changed: &[String], policy: &QualityPolicy) -> BoundaryScan {
    let mut result = BoundaryScan::default();
    let changed_set: HashSet<String> = changed.iter().cloned().collect();
    if changed_set.is_empty() {
        return result;
    }

    let mut graph: HashMap<String, Vec<String>> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = changed.iter().cloned().collect();
    let mut edge_count = 0usize;

    while let Some(file) = queue.pop_front() {
        if visited.len() >= MAX_GRAPH_FILES {
            result.truncated = true;
            break;
        }
        if !visited.insert(file.clone()) {
            continue;
        }
        if !matches!(
            language_of(&file),
            Language::Rust | Language::TypeScript | Language::JavaScript
        ) {
            continue;
        }
        let Some(content) = read_text(&project_dir.join(&file)) else {
            continue;
        };
        let imports = imports_of(project_dir, &file, &content);
        let mut targets = BTreeSet::new();
        for target in imports {
            if target == file || !project_dir.join(&target).is_file() {
                continue;
            }
            if targets.len() >= MAX_IMPORTS_PER_FILE || edge_count >= MAX_EDGES {
                result.truncated = true;
                break;
            }
            targets.insert(target);
        }
        edge_count += targets.len();
        let entry = graph.entry(file.clone()).or_default();
        for target in targets {
            entry.push(target.clone());
            if !visited.contains(&target) {
                queue.push_back(target);
            }
        }
    }
    result.files_scanned = visited.len();
    result.edges = edge_count;

    // Every changed file is a node even when it has no resolvable imports, so
    // a cycle it participates in is never missed because of the entry file.
    for file in &changed_set {
        graph.entry(file.clone()).or_default();
    }

    if policy.prevent_new_cycles {
        for component in strongly_connected(&graph) {
            if component.len() < 2 {
                continue;
            }
            if !component.iter().any(|file| changed_set.contains(file)) {
                continue;
            }
            let rule = cycle_rule(&component);
            let preview = component
                .iter()
                .take(6)
                .cloned()
                .collect::<Vec<_>>()
                .join(" -> ");
            let suffix = if component.len() > 6 {
                format!(" -> ... ({} files)", component.len())
            } else {
                format!(" -> {}", component[0])
            };
            result.findings.push(QualityFinding::new(
                rule,
                QualityLevel::Strict,
                Some(component[0].clone()),
                None,
                format!("dependency cycle: {preview}{suffix}"),
            ));
        }
    }

    if policy.enforce_module_boundaries && !policy.boundaries.is_empty() {
        let mut seen: HashSet<(String, String, usize)> = HashSet::new();
        for (source, targets) in &graph {
            if !changed_set.contains(source) {
                continue;
            }
            for target in targets {
                for (index, rule) in policy.boundaries.iter().enumerate() {
                    if !rule.matches(source, target)
                        || !seen.insert((source.clone(), target.clone(), index))
                    {
                        continue;
                    }
                    let reason = rule
                        .reason
                        .as_deref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default();
                    result.findings.push(QualityFinding::new(
                        "module_boundary",
                        QualityLevel::Strict,
                        Some(source.clone()),
                        None,
                        format!(
                            "`{source}` imports `{target}` across the forbidden boundary `{}` -> `{}`{reason}",
                            rule.from, rule.to
                        ),
                    ));
                }
            }
        }
    }

    result
}

fn read_text(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() as usize > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

fn imports_of(project_dir: &Path, rel: &str, content: &str) -> Vec<String> {
    match language_of(rel) {
        Language::Rust => rust_imports(project_dir, rel, content),
        Language::TypeScript | Language::JavaScript => script_imports(project_dir, rel, content),
        _ => Vec::new(),
    }
}

// -- Rust ---------------------------------------------------------------------

fn rust_imports(project_dir: &Path, rel: &str, content: &str) -> Vec<String> {
    let src_root = project_dir.join(rust_src_root(project_dir, rel));
    let module_dir = project_dir.join(rust_module_dir(rel));
    let mut out = BTreeSet::new();
    let mut pending = String::new();

    for line in content.lines().take(MAX_LINES) {
        let trimmed = line.trim();
        if pending.is_empty() {
            if trimmed.starts_with("//") || trimmed.starts_with("/*") {
                continue;
            }
            // `mod foo;` is a dependency edge too: it is how a module tree
            // becomes one.
            if let Some(rest) = trimmed
                .strip_prefix("pub mod ")
                .or_else(|| trimmed.strip_prefix("mod "))
            {
                if let Some(name) = rest.trim().strip_suffix(';') {
                    let name = name.trim();
                    if !name.is_empty() && !name.contains(' ') {
                        if let Some(target) = resolve_rust_module(&module_dir, project_dir, name) {
                            out.insert(target);
                        }
                    }
                }
                continue;
            }
        }

        let starts_use = trimmed.starts_with("use ")
            || trimmed.starts_with("pub use ")
            || (trimmed.starts_with("pub(") && trimmed.contains(") use "));
        if pending.is_empty() && !starts_use {
            continue;
        }
        pending.push(' ');
        pending.push_str(trimmed);
        if !pending.contains(';') {
            if pending.len() > 8_000 {
                pending.clear();
            }
            continue;
        }
        let statement = std::mem::take(&mut pending);
        for path in rust_use_paths(&statement) {
            if let Some(target) = resolve_rust_use(project_dir, &src_root, &module_dir, &path) {
                out.insert(target);
            }
        }
    }
    out.into_iter().take(MAX_IMPORTS_PER_FILE).collect()
}

fn rust_src_root(project_dir: &Path, rel: &str) -> PathBuf {
    let mut dir = Path::new(rel)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    loop {
        let absolute = project_dir.join(&dir);
        if absolute.join("lib.rs").is_file() || absolute.join("main.rs").is_file() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    Path::new(rel)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn rust_module_dir(rel: &str) -> PathBuf {
    let path = Path::new(rel);
    let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(stem, "mod" | "lib" | "main") {
        parent
    } else {
        parent.join(stem)
    }
}

fn resolve_rust_module(module_dir: &Path, project_dir: &Path, name: &str) -> Option<String> {
    for candidate in [
        module_dir.join(format!("{name}.rs")),
        module_dir.join(name).join("mod.rs"),
    ] {
        if candidate.is_file() {
            return normalise(project_dir, &candidate);
        }
    }
    None
}

/// Expand a `use` statement into full `::` paths (aliases and globs stripped).
fn rust_use_paths(statement: &str) -> Vec<String> {
    let mut body = statement.trim().trim_end_matches(';').trim();
    body = body.strip_prefix("pub ").unwrap_or(body);
    if let Some(rest) = body.strip_prefix("pub(") {
        if let Some(close) = rest.find(')') {
            body = rest[close + 1..].trim();
        }
    }
    let body = body.strip_prefix("use ").unwrap_or(body);
    expand_use_tree(body)
}

fn expand_use_tree(tree: &str) -> Vec<String> {
    let tree = tree.trim();
    if tree.is_empty() {
        return Vec::new();
    }
    let Some(open) = tree.find('{') else {
        let cleaned = tree
            .split(" as ")
            .next()
            .unwrap_or(tree)
            .trim()
            .trim_end_matches("::*")
            .trim_end_matches("::");
        return if cleaned.is_empty() {
            Vec::new()
        } else {
            vec![cleaned.to_string()]
        };
    };
    let Some(close) = tree.rfind('}') else {
        return Vec::new();
    };
    if close < open {
        return Vec::new();
    }
    let prefix = tree[..open].trim().trim_end_matches("::");
    let inner = &tree[open + 1..close];
    let suffix = tree[close + 1..]
        .trim()
        .trim_start_matches("::")
        .split(" as ")
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches("::");

    let mut out = Vec::new();
    for item in split_commas(inner) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        // `use a::{self, b}` means `a` and `a::b`.
        if item == "self" {
            if !prefix.is_empty() {
                out.push(prefix.to_string());
            }
            continue;
        }
        for expanded in expand_use_tree(item) {
            let mut combined = if prefix.is_empty() {
                expanded
            } else if let Some(rest) = expanded.strip_prefix("self::") {
                format!("{prefix}::{rest}")
            } else if expanded == "self" {
                prefix.to_string()
            } else {
                format!("{prefix}::{expanded}")
            };
            if !suffix.is_empty() {
                combined = format!("{combined}::{suffix}");
            }
            out.push(combined);
        }
    }
    out
}

fn split_commas(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (index, ch) in inner.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    parts
}

fn resolve_rust_use(
    project_dir: &Path,
    src_root: &Path,
    module_dir: &Path,
    raw: &str,
) -> Option<String> {
    let segments: Vec<&str> = raw
        .split("::")
        .map(str::trim)
        .filter(|segment| !segment.is_empty() && *segment != "*")
        .collect();
    if segments.is_empty() {
        return None;
    }

    let mut base = module_dir.to_path_buf();
    let mut index = 0;
    while index < segments.len() {
        match segments[index] {
            "crate" => {
                base = src_root.to_path_buf();
                index += 1;
            }
            "self" => {
                index += 1;
            }
            "super" => {
                base = base
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| src_root.to_path_buf());
                index += 1;
            }
            _ => break,
        }
    }
    let rest = &segments[index..];
    if rest.is_empty() {
        return None;
    }
    let joined: PathBuf = rest.iter().collect();
    let mut candidates = vec![
        base.join(&joined).with_extension("rs"),
        base.join(&joined).join("mod.rs"),
    ];
    // The last segment may be an item, not a module: `use crate::quality::check`.
    if rest.len() > 1 {
        let parent: PathBuf = rest[..rest.len() - 1].iter().collect();
        candidates.push(base.join(&parent).with_extension("rs"));
    }
    candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| normalise(project_dir, candidate))
}

// -- TypeScript / JavaScript ---------------------------------------------------

fn script_imports(project_dir: &Path, rel: &str, content: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    for line in content.lines().take(MAX_LINES) {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        if !(trimmed.contains("import")
            || trimmed.contains("require(")
            || trimmed.contains("export "))
        {
            continue;
        }
        for specifier in quoted_strings(trimmed) {
            if let Some(target) = resolve_script_specifier(project_dir, rel, &specifier) {
                out.insert(target);
            }
        }
    }
    out.into_iter().take(MAX_IMPORTS_PER_FILE).collect()
}

/// Quoted strings on a line. Import lines only quote specifiers in practice,
/// so this avoids a full JS parser while staying honest about what it reads.
fn quoted_strings(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match quote {
            Some(q) => {
                if escaped {
                    current.push(ch);
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    out.push(std::mem::take(&mut current));
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' || ch == '`' {
                    quote = Some(ch);
                    current.clear();
                }
            }
        }
    }
    out
}

fn resolve_script_specifier(project_dir: &Path, from: &str, specifier: &str) -> Option<String> {
    let specifier = specifier
        .split(['?', '#'])
        .next()
        .unwrap_or(specifier)
        .trim();
    if specifier.is_empty() {
        return None;
    }
    let base = Path::new(from)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let candidate: PathBuf = if let Some(rest) = specifier.strip_prefix("@/") {
        let mut found = None;
        for root in ["apps/desktop/src", "src"] {
            if project_dir.join(root).is_dir() {
                found = Some(PathBuf::from(root).join(rest));
                break;
            }
        }
        found?
    } else if specifier.starts_with('.') {
        base.join(specifier)
    } else if let Some(rest) = specifier.strip_prefix('/') {
        PathBuf::from(rest)
    } else {
        // A bare specifier is a package, not a project file.
        return None;
    };
    let candidate = project_dir.join(candidate);

    if candidate.is_file() {
        return normalise(project_dir, &candidate);
    }
    for extension in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "css"] {
        let with_extension = candidate.with_extension(extension);
        if with_extension.is_file() {
            return normalise(project_dir, &with_extension);
        }
    }
    for index in ["index.ts", "index.tsx", "index.js", "index.jsx"] {
        let index_file = candidate.join(index);
        if index_file.is_file() {
            return normalise(project_dir, &index_file);
        }
    }
    None
}

// -- shared -------------------------------------------------------------------

fn normalise(project_dir: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(project_dir).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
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

fn cycle_rule(paths: &[String]) -> String {
    if paths.len() <= 16 {
        return format!("cycle:{}", paths.join("|"));
    }
    let head = paths[..16].join("|");
    format!(
        "cycle:{head}#{}:{:016x}",
        paths.len(),
        crate::hash::fnv1a(paths.join("|").as_bytes())
    )
}

/// Kosaraju's SCC over the file graph. Iterative, so a long chain cannot blow
/// the stack.
fn strongly_connected(graph: &HashMap<String, Vec<String>>) -> Vec<Vec<String>> {
    let mut nodes: Vec<String> = graph.keys().cloned().collect();
    nodes.sort();

    let mut visited: HashSet<String> = HashSet::new();
    let mut order: Vec<String> = Vec::new();
    for node in &nodes {
        if !visited.insert(node.clone()) {
            continue;
        }
        let mut stack: Vec<(String, usize)> = vec![(node.clone(), 0)];
        loop {
            let Some((current, next)) = stack.last().map(|(n, i)| (n.clone(), *i)) else {
                break;
            };
            let neighbours = graph.get(&current).map(Vec::as_slice).unwrap_or(&[]);
            if next < neighbours.len() {
                if let Some(top) = stack.last_mut() {
                    top.1 += 1;
                }
                let neighbour = neighbours[next].clone();
                if visited.insert(neighbour.clone()) {
                    stack.push((neighbour, 0));
                }
            } else {
                order.push(current);
                stack.pop();
            }
        }
    }

    let mut reverse: HashMap<String, Vec<String>> = HashMap::new();
    for (source, targets) in graph {
        for target in targets {
            reverse
                .entry(target.clone())
                .or_default()
                .push(source.clone());
        }
    }
    for targets in reverse.values_mut() {
        targets.sort();
    }

    let mut assigned: HashSet<String> = HashSet::new();
    let mut components = Vec::new();
    for node in order.iter().rev() {
        if !assigned.insert(node.clone()) {
            continue;
        }
        let mut component = Vec::new();
        let mut stack = vec![node.clone()];
        while let Some(current) = stack.pop() {
            component.push(current.clone());
            for previous in reverse.get(&current).cloned().unwrap_or_default() {
                if assigned.insert(previous.clone()) {
                    stack.push(previous);
                }
            }
        }
        component.sort();
        components.push(component);
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::BoundaryRule;
    use crate::tests_support::TempProject;

    #[test]
    fn a_new_rust_cycle_is_strict() {
        let project = TempProject::new("cycles-rust");
        project.file("src/lib.rs", "pub mod a;\npub mod b;\n");
        project.file("src/a.rs", "use crate::b::b;\npub fn a() { b(); }\n");
        project.file("src/b.rs", "use crate::a::a;\npub fn b() { a(); }\n");

        let scan = scan(
            project.path(),
            &["src/a.rs".to_string()],
            &QualityPolicy::default(),
        );
        let cycles: Vec<_> = scan
            .findings
            .iter()
            .filter(|f| f.rule.starts_with("cycle:"))
            .collect();
        assert_eq!(cycles.len(), 1, "{:#?}", scan.findings);
        assert_eq!(cycles[0].level, QualityLevel::Strict);
        assert!(cycles[0].rule.contains("src/a.rs"));
        assert!(cycles[0].rule.contains("src/b.rs"));
    }

    #[test]
    fn a_one_way_dependency_is_not_a_cycle() {
        let project = TempProject::new("cycles-one-way");
        project.file("src/lib.rs", "pub mod a;\npub mod b;\n");
        project.file("src/a.rs", "use crate::b::b;\npub fn a() { b(); }\n");
        project.file("src/b.rs", "pub fn b() {}\n");
        let scan = scan(
            project.path(),
            &["src/a.rs".to_string(), "src/b.rs".to_string()],
            &QualityPolicy::default(),
        );
        assert!(scan.findings.is_empty(), "{:#?}", scan.findings);
    }

    #[test]
    fn a_new_typescript_cycle_is_detected() {
        let project = TempProject::new("cycles-ts");
        project.file(
            "src/a.ts",
            "import { b } from './b';\nexport const a = b;\n",
        );
        project.file(
            "src/b.ts",
            "import { a } from './a';\nexport const b = a;\n",
        );
        let scan = scan(
            project.path(),
            &["src/a.ts".to_string()],
            &QualityPolicy::default(),
        );
        assert_eq!(
            scan.findings
                .iter()
                .filter(|f| f.rule.starts_with("cycle:"))
                .count(),
            1,
            "{:#?}",
            scan.findings
        );
    }

    #[test]
    fn forbidden_boundary_imports_are_reported_for_changed_files() {
        let project = TempProject::new("boundary");
        project.file("src/ui/button.tsx", "import { api } from '../data/api';\n");
        project.file("src/data/api.ts", "export const api = 1;\n");
        let policy = QualityPolicy {
            boundaries: vec![BoundaryRule {
                from: "src/ui".to_string(),
                to: "src/data".to_string(),
                reason: Some("ui must not call data directly".to_string()),
            }],
            ..QualityPolicy::default()
        };
        let scan = scan(project.path(), &["src/ui/button.tsx".to_string()], &policy);
        let boundary: Vec<_> = scan
            .findings
            .iter()
            .filter(|f| f.rule == "module_boundary")
            .collect();
        assert_eq!(boundary.len(), 1, "{:#?}", scan.findings);
        assert!(boundary[0]
            .message
            .contains("ui must not call data directly"));
    }

    #[test]
    fn unchanged_files_do_not_introduce_boundary_findings() {
        let project = TempProject::new("boundary-unchanged");
        project.file("src/ui/button.tsx", "import { api } from '../data/api';\n");
        project.file("src/data/api.ts", "export const api = 1;\n");
        let policy = QualityPolicy {
            boundaries: vec![BoundaryRule {
                from: "src/ui".to_string(),
                to: "src/data".to_string(),
                reason: None,
            }],
            ..QualityPolicy::default()
        };
        let scan = scan(project.path(), &["src/data/api.ts".to_string()], &policy);
        assert!(scan.findings.is_empty(), "{:#?}", scan.findings);
    }

    #[test]
    fn use_trees_expand_to_full_paths() {
        let paths = rust_use_paths("use crate::{alpha::beta, gamma::{self, delta as d}};");
        assert!(
            paths.contains(&"crate::alpha::beta".to_string()),
            "{paths:?}"
        );
        assert!(paths.contains(&"crate::gamma".to_string()), "{paths:?}");
        assert!(
            paths.contains(&"crate::gamma::delta".to_string()),
            "{paths:?}"
        );
    }

    #[test]
    fn a_small_scan_is_not_marked_truncated() {
        let project = TempProject::new("cycles-small");
        for i in 0..6 {
            project.file(
                &format!("src/m{i}.ts"),
                &format!("import './m{}';\n", (i + 1) % 6),
            );
        }
        let small = scan(
            project.path(),
            &["src/m0.ts".to_string()],
            &QualityPolicy::default(),
        );
        assert!(!small.truncated);
        assert!(small.files_scanned >= 6);
    }
}
