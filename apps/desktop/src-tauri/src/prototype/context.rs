//! `prototype.context` and `prototype.search`.
//!
//! Both are read-only. Vanta enrichment is best-effort: a project with no open
//! Vanta service (or an index that has never seen `.haru/components`) returns
//! the files with an empty hint set rather than an error. Vanta is queried
//! through its public service seam, never by opening a store of our own.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{sha256_hex, FileContext};

/// One symbol Vanta resolved for a component file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VantaSymbol {
    pub name: String,
    pub path: Option<String>,
    pub kind: String,
    pub symbol_id: u64,
}

/// One relationship Vanta's graph resolved around a component symbol.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VantaUsage {
    pub symbol: String,
    pub from: String,
    pub to: String,
    pub kind: String,
}

/// Vanta's contribution to a context read. Empty when no service is open.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VantaHints {
    pub available: bool,
    pub revision: Option<String>,
    pub symbols: Vec<VantaSymbol>,
    pub usages: Vec<VantaUsage>,
}

/// One prop the component source actually declares: a TSX/JSX prop name or an
/// HTML/SVG attribute. `kind` says which, and `value` is only set when the
/// source has a literal attribute value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentProp {
    pub name: String,
    pub kind: String,
    /// The declared TS type for a TSX prop, when the source has one.
    pub prop_type: Option<String>,
    pub value: Option<String>,
    pub file: String,
    pub line: Option<u32>,
}

/// One CSS custom property defined or referenced by a component file. `value`
/// is `None` when the file only references the token (`var(--x)`), which is a
/// real state rather than an invented value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DesignToken {
    pub name: String,
    pub value: Option<String>,
    pub file: String,
    pub line: Option<u32>,
}

/// One Vanta-resolved usage flattened for the inspector.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentUsage {
    pub file: String,
    pub line: Option<u32>,
    pub snippet: String,
}

/// The context tool's payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentContext {
    pub id: String,
    pub name: String,
    pub description: String,
    pub entry: Option<String>,
    /// A revision label: the Vanta revision when open, else a content-derived
    /// revision. Always paired with `sourceHash`.
    pub source_revision: String,
    /// SHA-256 over the sorted `(path, file hash)` pairs.
    pub source_hash: String,
    pub files: Vec<FileContext>,
    pub props: Vec<ComponentProp>,
    pub tokens: Vec<DesignToken>,
    pub usages: Vec<ComponentUsage>,
    pub vanta: VantaHints,
}

/// One ranked component in a search result.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentSearchHit {
    pub id: String,
    pub name: String,
    pub description: String,
    pub score: i64,
    pub reasons: Vec<String>,
}

const MAX_SYMBOL_TOKENS: usize = 12;
const MAX_SYMBOL_HITS: usize = 24;
const MAX_USAGE_TOKENS: usize = 3;
const MAX_USAGES: usize = 20;
const MAX_SEARCH_LIMIT: usize = 50;

/// Read one component through the component store and enrich it with Vanta.
pub fn component_context(
    project_dir: &str,
    component_id: &str,
) -> Result<ComponentContext, String> {
    let component = crate::components::read(project_dir, component_id)?;
    let mut files = Vec::with_capacity(component.files.len());
    let mut revision_parts = Vec::with_capacity(component.files.len());
    for file in &component.files {
        let hash = sha256_hex(file.content.as_bytes());
        revision_parts.push(format!("{}:{}", file.path, hash));
        files.push(FileContext {
            path: file.path.clone(),
            content: file.content.clone(),
            hash,
        });
    }
    revision_parts.sort();
    let source_hash = sha256_hex(revision_parts.join("\n").as_bytes());
    let props = component_props(&files);
    let tokens = design_tokens(&files);
    let vanta = vanta_hints(project_dir, &files);
    let usages = vanta
        .usages
        .iter()
        .map(|usage| ComponentUsage {
            file: usage.from.clone(),
            line: None,
            snippet: format!("{} → {} ({})", usage.from, usage.to, usage.kind),
        })
        .collect();
    let source_revision = vanta
        .revision
        .clone()
        .unwrap_or_else(|| format!("fs:{}", &source_hash[..12]));
    let entry = component
        .files
        .iter()
        .find(|file| {
            let lower = file.path.to_ascii_lowercase();
            lower.ends_with(".html")
                || lower.ends_with(".htm")
                || lower.ends_with(".tsx")
                || lower.ends_with(".jsx")
        })
        .map(|file| file.path.clone());
    Ok(ComponentContext {
        id: component.info.id,
        name: component.info.name,
        description: component.info.description,
        entry,
        source_revision,
        source_hash,
        files,
        props,
        tokens,
        usages,
        vanta,
    })
}

/// Rank the project's components for a free-text query.
///
/// Deterministic: the same query and the same component tree always produce the
/// same order (score, then name, then id). Vanta adds a reason only when it can
/// resolve the query to a symbol in one of the component's files.
pub fn search_components(
    project_dir: &str,
    query: &str,
) -> Result<Vec<ComponentSearchHit>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("prototype.search needs a non-empty query".to_string());
    }
    let lower = query.to_ascii_lowercase();
    let terms: Vec<String> = lower
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
        .filter(|term| term.len() >= 2)
        .map(str::to_string)
        .collect();

    let vanta_paths = vanta_symbol_paths(project_dir, query, &terms);

    let mut hits = Vec::new();
    for info in crate::components::list(project_dir) {
        let mut score: i64 = 0;
        let mut reasons = Vec::new();
        let name = info.name.to_ascii_lowercase();
        let description = info.description.to_ascii_lowercase();
        if name == lower {
            score += 120;
            reasons.push("name is an exact match".to_string());
        } else if name.contains(&lower) {
            score += 80;
            reasons.push("name contains the query".to_string());
        }
        for term in &terms {
            if name.contains(term) {
                score += 20;
                reasons.push(format!("name contains '{term}'"));
            }
            if description.contains(term) {
                score += 12;
                reasons.push(format!("description contains '{term}'"));
            }
        }

        // File paths and symbols come from the component store, which is bounded
        // and already containment-checked.
        if let Ok(component) = crate::components::read(project_dir, &info.id) {
            for file in &component.files {
                let path_lower = file.path.to_ascii_lowercase();
                for term in &terms {
                    if path_lower.contains(term) {
                        score += 8;
                        reasons.push(format!("file path contains '{term}'"));
                        break;
                    }
                }
                for symbol in identifiers(&file.content, 40) {
                    let symbol_lower = symbol.to_ascii_lowercase();
                    if symbol_lower == lower {
                        score += 15;
                        reasons.push(format!("file symbol '{symbol}' matches"));
                    } else if terms.iter().any(|term| symbol_lower.contains(term)) {
                        score += 4;
                        reasons.push(format!("file symbol '{symbol}' is related"));
                    }
                }
            }
        }

        if !vanta_paths.is_empty() {
            let folder_paths: BTreeSet<String> = crate::components::read(project_dir, &info.id)
                .map(|component| {
                    component
                        .files
                        .iter()
                        .map(|file| format!(".haru/components/{}/{}", info.id, file.path))
                        .collect()
                })
                .unwrap_or_default();
            if folder_paths.iter().any(|path| vanta_paths.contains(path)) {
                score += 30;
                reasons.push("Vanta resolved the query in this component".to_string());
            }
        }

        reasons.dedup();
        hits.push(ComponentSearchHit {
            id: info.id,
            name: info.name,
            description: info.description,
            score,
            reasons,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    hits.truncate(MAX_SEARCH_LIMIT);
    Ok(hits)
}

// -- Source-derived props and tokens -----------------------------------------

const MAX_PROPS: usize = 80;
const MAX_TOKENS: usize = 80;

fn component_props(files: &[FileContext]) -> Vec<ComponentProp> {
    let mut out = Vec::new();
    for file in files {
        let lower = file.path.to_ascii_lowercase();
        if lower.ends_with(".tsx") || lower.ends_with(".jsx") {
            out.extend(tsx_props(file));
        } else if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".svg") {
            out.extend(html_attributes(file));
        }
        if out.len() >= MAX_PROPS {
            break;
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|prop| seen.insert((prop.name.clone(), prop.kind.clone(), prop.value.clone())));
    out.truncate(MAX_PROPS);
    out
}

/// Attributes written on real HTML/SVG tags. Comments and raw script/style
/// bodies are skipped so markup-looking strings do not become props.
fn html_attributes(file: &FileContext) -> Vec<ComponentProp> {
    let content = &file.content;
    let bytes = content.as_bytes();
    let lower = content.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        if content[index..].starts_with("<!--") {
            match content[index..].find("-->") {
                Some(offset) => {
                    index += offset + 3;
                    continue;
                }
                None => break,
            }
        }
        let mut cursor = index + 1;
        if matches!(bytes.get(cursor), Some(&b'/') | Some(&b'!') | Some(&b'?')) {
            index = cursor + 1;
            continue;
        }
        let name_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_alphanumeric() || matches!(bytes[cursor], b'-' | b':'))
        {
            cursor += 1;
        }
        let tag = content[name_start..cursor].to_ascii_lowercase();
        loop {
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= bytes.len() {
                break;
            }
            if bytes[cursor] == b'>' {
                cursor += 1;
                break;
            }
            if bytes[cursor] == b'/' {
                cursor += 1;
                continue;
            }
            let attr_start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && !matches!(bytes[cursor], b'=' | b'>' | b'/')
            {
                cursor += 1;
            }
            if attr_start == cursor {
                cursor += 1;
                continue;
            }
            let name = content[attr_start..cursor].to_string();
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            let mut value = None;
            if bytes.get(cursor) == Some(&b'=') {
                cursor += 1;
                while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                match bytes.get(cursor).copied() {
                    Some(quote @ (b'"' | b'\'')) => {
                        cursor += 1;
                        let start = cursor;
                        while cursor < bytes.len() && bytes[cursor] != quote {
                            cursor += 1;
                        }
                        value = Some(content[start..cursor].to_string());
                        if cursor < bytes.len() {
                            cursor += 1;
                        }
                    }
                    Some(_) => {
                        let start = cursor;
                        while cursor < bytes.len()
                            && !bytes[cursor].is_ascii_whitespace()
                            && !matches!(bytes[cursor], b'>' | b'/')
                        {
                            cursor += 1;
                        }
                        value = Some(content[start..cursor].to_string());
                    }
                    None => {}
                }
            }
            out.push(ComponentProp {
                name,
                kind: "html-attribute".to_string(),
                prop_type: None,
                value,
                file: file.path.clone(),
                line: Some(line_of(content, attr_start)),
            });
            if out.len() >= MAX_PROPS {
                return out;
            }
        }
        if !tag.is_empty() && (tag == "script" || tag == "style") {
            let close = format!("</{tag}");
            if let Some(offset) = lower[cursor..].find(&close) {
                cursor += offset;
            }
        }
        index = cursor.max(index + 1);
    }
    out
}

fn tsx_props(file: &FileContext) -> Vec<ComponentProp> {
    let language: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TSX.into();
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&language).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(&file.content, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut declared_types = BTreeMap::new();
    collect_declared_props(
        tree.root_node(),
        &file.content,
        file,
        &mut out,
        &mut declared_types,
    );
    collect_parameter_props(
        tree.root_node(),
        &file.content,
        file,
        &mut out,
        &declared_types,
    );
    out
}

fn collect_declared_props(
    node: tree_sitter::Node,
    source: &str,
    file: &FileContext,
    out: &mut Vec<ComponentProp>,
    types: &mut BTreeMap<String, String>,
) {
    if matches!(
        node.kind(),
        "interface_declaration" | "type_alias_declaration"
    ) {
        let mut cursor = node.walk();
        let name = node
            .children(&mut cursor)
            .find(|child| child.kind() == "type_identifier")
            .map(|child| node_text(child, source).to_string());
        if name.is_some_and(|name| name.ends_with("Props")) {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == "object_type" {
                    collect_property_signatures(child, source, file, out, types);
                }
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_declared_props(child, source, file, out, types);
    }
}

fn collect_property_signatures(
    node: tree_sitter::Node,
    source: &str,
    file: &FileContext,
    out: &mut Vec<ComponentProp>,
    types: &mut BTreeMap<String, String>,
) {
    if node.kind() == "property_signature" {
        let name = first_child(node, "property_identifier")
            .map(|child| node_text(child, source).to_string());
        if let Some(name) = name {
            let ty = first_child(node, "type_annotation")
                .map(|child| {
                    node_text(child, source)
                        .trim_start_matches(':')
                        .trim()
                        .to_string()
                })
                .filter(|ty| !ty.is_empty())
                .unwrap_or_else(|| "prop".to_string());
            types.insert(name.clone(), ty.clone());
            out.push(ComponentProp {
                name,
                kind: "tsx-prop".to_string(),
                prop_type: Some(ty),
                value: None,
                file: file.path.clone(),
                line: Some(line_of(source, node.start_byte())),
            });
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_property_signatures(child, source, file, out, types);
    }
}

fn collect_parameter_props(
    node: tree_sitter::Node,
    source: &str,
    file: &FileContext,
    out: &mut Vec<ComponentProp>,
    types: &BTreeMap<String, String>,
) {
    if matches!(node.kind(), "required_parameter" | "optional_parameter") {
        let annotation = first_child(node, "type_annotation")
            .map(|child| {
                node_text(child, source)
                    .trim_start_matches(':')
                    .trim()
                    .to_string()
            })
            .unwrap_or_default();
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() != "object_pattern" {
                continue;
            }
            let mut inner = child.walk();
            for pattern in child.children(&mut inner) {
                let name = match pattern.kind() {
                    "shorthand_property_identifier_pattern" => {
                        Some(node_text(pattern, source).to_string())
                    }
                    "pair_pattern" => first_child(pattern, "property_identifier")
                        .map(|key| node_text(key, source).to_string()),
                    "object_assignment_pattern" => {
                        first_descendant(pattern, "shorthand_property_identifier_pattern")
                            .map(|key| node_text(key, source).to_string())
                    }
                    _ => None,
                };
                if let Some(name) = name {
                    let ty = types
                        .get(&name)
                        .cloned()
                        .filter(|ty| !ty.is_empty())
                        .unwrap_or_else(|| {
                            if annotation.is_empty() {
                                "prop".to_string()
                            } else {
                                annotation.clone()
                            }
                        });
                    out.push(ComponentProp {
                        name,
                        kind: "tsx-prop".to_string(),
                        prop_type: Some(ty),
                        value: None,
                        file: file.path.clone(),
                        line: Some(line_of(source, pattern.start_byte())),
                    });
                }
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_parameter_props(child, source, file, out, types);
    }
}

fn node_text<'a>(node: tree_sitter::Node, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

fn first_child<'tree>(
    node: tree_sitter::Node<'tree>,
    kind: &str,
) -> Option<tree_sitter::Node<'tree>> {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .find(|child| child.kind() == kind);
    found
}

fn first_descendant<'tree>(
    node: tree_sitter::Node<'tree>,
    kind: &str,
) -> Option<tree_sitter::Node<'tree>> {
    if node.kind() == kind {
        return Some(node);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(found) = first_descendant(child, kind) {
            return Some(found);
        }
    }
    None
}

fn design_tokens(files: &[FileContext]) -> Vec<DesignToken> {
    let mut definitions: BTreeMap<String, DesignToken> = BTreeMap::new();
    let mut references: BTreeMap<String, (String, Option<u32>)> = BTreeMap::new();
    for file in files {
        let bytes = file.content.as_bytes();
        let mut index = 0;
        while index + 2 < bytes.len() {
            if bytes[index] == b'-' && bytes[index + 1] == b'-' {
                let start = index;
                let mut cursor = index + 2;
                while cursor < bytes.len()
                    && (bytes[cursor].is_ascii_alphanumeric()
                        || matches!(bytes[cursor], b'-' | b'_'))
                {
                    cursor += 1;
                }
                if cursor > start + 2 {
                    let name = file.content[start..cursor].to_string();
                    let mut probe = cursor;
                    while probe < bytes.len() && bytes[probe].is_ascii_whitespace() {
                        probe += 1;
                    }
                    if bytes.get(probe) == Some(&b':') {
                        let value_start = probe + 1;
                        let mut end = value_start;
                        while end < bytes.len() && !matches!(bytes[end], b';' | b'}' | b'\n') {
                            end += 1;
                        }
                        let value = file.content[value_start..end].trim().to_string();
                        definitions.entry(name.clone()).or_insert(DesignToken {
                            name,
                            value: Some(value),
                            file: file.path.clone(),
                            line: Some(line_of(&file.content, start)),
                        });
                    } else if is_var_reference(&file.content, start) {
                        references
                            .entry(name)
                            .or_insert((file.path.clone(), Some(line_of(&file.content, start))));
                    }
                    index = cursor;
                    continue;
                }
            }
            index += 1;
        }
    }
    let mut out: Vec<DesignToken> = definitions.into_values().collect();
    for (name, (file, line)) in references {
        if !out.iter().any(|token| token.name == name) {
            out.push(DesignToken {
                name,
                value: None,
                file,
                line,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.truncate(MAX_TOKENS);
    out
}

fn is_var_reference(content: &str, start: usize) -> bool {
    content[..start].trim_end().ends_with("var(")
}

fn line_of(content: &str, position: usize) -> u32 {
    content[..position.min(content.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count() as u32
        + 1
}

/// Vanta's symbols and usages for the identifiers found in `files`.
fn vanta_hints(project_dir: &str, files: &[FileContext]) -> VantaHints {
    let Some(shared) = crate::vanta::service::global_registry().get(Path::new(project_dir)) else {
        return VantaHints::default();
    };
    let service = shared.lock();
    let revision = Some(format!("vanta:{}", service.revision()));
    let direct = service.index().direct();
    let mut hints = VantaHints {
        available: true,
        revision,
        symbols: Vec::new(),
        usages: Vec::new(),
    };

    let tokens = collect_tokens(files, MAX_SYMBOL_TOKENS);
    for token in &tokens {
        for hit in direct.candidates(token).into_iter().take(4) {
            hints.symbols.push(VantaSymbol {
                name: token.clone(),
                path: direct.path_of_id(hit.file).map(str::to_string),
                kind: format!("{:?}", hit.kind).to_ascii_lowercase(),
                symbol_id: hit.symbol.raw(),
            });
            if hints.symbols.len() >= MAX_SYMBOL_HITS {
                break;
            }
        }
        if hints.symbols.len() >= MAX_SYMBOL_HITS {
            break;
        }
    }

    // Usages are the graph's edges around a token. Building the snapshot is the
    // expensive part, so it happens at most once and only when the index has
    // symbols at all.
    if service.index_stats().symbols > 0 {
        if let Ok(snapshot) = crate::vanta::graph::snapshot_for(&service) {
            for token in tokens.iter().take(MAX_USAGE_TOKENS) {
                let Ok(graph) = crate::vanta::graph::search(&snapshot, token, Some(8)) else {
                    continue;
                };
                let labels: std::collections::HashMap<&str, &str> = graph
                    .nodes
                    .iter()
                    .map(|node| (node.id.as_str(), node.label.as_str()))
                    .collect();
                for edge in graph.edges.iter().take(8) {
                    hints.usages.push(VantaUsage {
                        symbol: token.clone(),
                        from: labels
                            .get(edge.source.as_str())
                            .copied()
                            .unwrap_or(edge.source.as_str())
                            .to_string(),
                        to: labels
                            .get(edge.target.as_str())
                            .copied()
                            .unwrap_or(edge.target.as_str())
                            .to_string(),
                        kind: edge.kind.clone(),
                    });
                    if hints.usages.len() >= MAX_USAGES {
                        break;
                    }
                }
                if hints.usages.len() >= MAX_USAGES {
                    break;
                }
            }
        }
    }
    hints
}

/// Canonical project-relative paths Vanta associates with the query.
fn vanta_symbol_paths(project_dir: &str, query: &str, terms: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some(shared) = crate::vanta::service::global_registry().get(Path::new(project_dir)) else {
        return out;
    };
    let service = shared.lock();
    let direct = service.index().direct();
    let mut names = vec![query.to_string()];
    names.extend(terms.iter().cloned());
    for name in names {
        for hit in direct.candidates(&name).into_iter().take(16) {
            if let Some(path) = direct.path_of_id(hit.file) {
                out.insert(path.replace('\\', "/"));
            }
        }
    }
    out
}

/// Identifiers in source order, deduplicated and bounded. Keywords are skipped
/// so Vanta is asked about names rather than about the language.
fn collect_tokens(files: &[FileContext], limit: usize) -> Vec<String> {
    let mut seen = BTreeSet::new();
    for file in files {
        for token in identifiers(&file.content, limit * 4) {
            if !is_keyword(&token) {
                seen.insert(token);
            }
            if seen.len() >= limit {
                return seen.into_iter().collect();
            }
        }
    }
    seen.into_iter().collect()
}

/// A bounded identifier scan. Deliberately lexical: this is only a source of
/// candidate names for Vanta's exact-match index, not a parser.
pub(crate) fn identifiers(source: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_string: Option<char> = None;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let chars: Vec<char> = source.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        let next = chars.get(index + 1).copied();
        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
            }
            index += 1;
            continue;
        }
        if in_block_comment {
            if ch == '*' && next == Some('/') {
                in_block_comment = false;
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        if let Some(quote) = in_string {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == quote {
                in_string = None;
            }
            index += 1;
            continue;
        }
        if ch == '/' && next == Some('/') {
            in_line_comment = true;
            index += 2;
            continue;
        }
        if ch == '/' && next == Some('*') {
            in_block_comment = true;
            index += 2;
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            in_string = Some(ch);
            index += 1;
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            push_identifier(&mut out, &mut current, limit);
        }
        if out.len() >= limit {
            break;
        }
        index += 1;
    }
    if !current.is_empty() {
        push_identifier(&mut out, &mut current, limit);
    }
    out.truncate(limit);
    out
}

fn push_identifier(out: &mut Vec<String>, current: &mut String, _limit: usize) {
    let token = std::mem::take(current);
    if token.len() >= 3
        && token.chars().any(|ch| ch.is_ascii_alphabetic())
        && !is_keyword(&token)
        && !out.contains(&token)
    {
        out.push(token);
    }
}

fn is_keyword(token: &str) -> bool {
    matches!(
        token,
        "const"
            | "let"
            | "var"
            | "function"
            | "return"
            | "export"
            | "import"
            | "from"
            | "default"
            | "class"
            | "interface"
            | "type"
            | "extends"
            | "string"
            | "number"
            | "boolean"
            | "true"
            | "false"
            | "null"
            | "undefined"
            | "this"
            | "props"
            | "React"
            | "div"
            | "span"
            | "button"
            | "style"
            | "className"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prototype::test_support::{temp_project, write_component};

    #[test]
    fn context_returns_files_hash_and_revision() {
        let root = temp_project("context");
        write_component(
            &root,
            "hero-card",
            &[
                ("index.html", "<div class=\"hero\">Hi</div>"),
                ("styles.css", ".hero { padding: 8px; }"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let context = component_context(&dir, "hero-card").unwrap();
        assert_eq!(context.id, "hero-card");
        assert_eq!(context.files.len(), 2);
        assert!(context.source_hash.len() == 64);
        assert!(context.source_revision.starts_with("fs:"));
        assert_eq!(context.entry.as_deref(), Some("index.html"));
        assert!(
            !context.vanta.available,
            "no Vanta service in a temp project"
        );
        assert!(context.vanta.symbols.is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn search_ranks_name_matches_first() {
        let root = temp_project("search");
        write_component(&root, "hero-card", &[("index.html", "<div>hero</div>")]);
        write_component(&root, "footer-note", &[("index.html", "<div>footer</div>")]);
        write_component(
            &root,
            "settings-panel",
            &[("index.html", "<div>settings</div>")],
        );
        let dir = root.to_string_lossy().to_string();
        let hits = search_components(&dir, "hero").unwrap();
        assert_eq!(hits[0].id, "hero-card");
        assert!(hits[0].score > hits[1].score);
        let empty = search_components(&dir, "   ");
        assert!(empty.is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn identifier_scan_skips_comments_strings_and_keywords() {
        let source = r#"
            // padding should not be a token
            const value = "gap should not be a token";
            /* radius too */
            function heroCard(paddingValue: number) { return paddingValue; }
        "#;
        let tokens = identifiers(source, 50);
        assert!(tokens.contains(&"heroCard".to_string()));
        assert!(tokens.contains(&"paddingValue".to_string()));
        assert!(!tokens.contains(&"padding".to_string()));
        assert!(!tokens.contains(&"gap".to_string()));
        assert!(!tokens.contains(&"radius".to_string()));
        assert!(!tokens.contains(&"const".to_string()));
    }
}
