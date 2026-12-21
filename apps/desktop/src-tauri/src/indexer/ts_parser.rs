use super::parser::{ParsedFile, ParsedImport, ParsedSymbol};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How many per-file trees to retain for incremental re-parsing.
const CACHE_MAX_ENTRIES: usize = 64;

/// Time budget for an incremental re-parse. Small edits (the common case)
/// finish well within it; large rewrites spill to a background thread.
const INCREMENTAL_BUDGET_MICROS: u64 = 1500;

/// Time budget for a cold (first-time) parse. Pathological files can't hang a
/// parse worker; whatever symbols were extracted before the budget expires
/// are kept via the failed-parse fallback path.
const COLD_PARSE_TIMEOUT_MICROS: u64 = 1_000_000;

/// A previously parsed tree plus the content it was parsed from, keyed by path.
struct CachedTree {
    tree: tree_sitter::Tree,
    content: String,
    hash: u64,
}

pub struct TsParser {
    rust_parser: tree_sitter::Parser,
    ts_parser: tree_sitter::Parser,
    python_parser: tree_sitter::Parser,
    go_parser: tree_sitter::Parser,
    c_parser: tree_sitter::Parser,
    cpp_parser: tree_sitter::Parser,
    cache: HashMap<PathBuf, CachedTree>,
}

impl TsParser {
    pub fn new() -> Result<Self, String> {
        let mut rust_parser = tree_sitter::Parser::new();
        rust_parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .map_err(|e| format!("Failed to load Rust grammar: {}", e))?;

        let mut ts_parser = tree_sitter::Parser::new();
        ts_parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .map_err(|e| format!("Failed to load TypeScript grammar: {}", e))?;

        let mut python_parser = tree_sitter::Parser::new();
        python_parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .map_err(|e| format!("Failed to load Python grammar: {}", e))?;

        let mut go_parser = tree_sitter::Parser::new();
        go_parser
            .set_language(&tree_sitter_go::LANGUAGE.into())
            .map_err(|e| format!("Failed to load Go grammar: {}", e))?;

        let mut c_parser = tree_sitter::Parser::new();
        c_parser
            .set_language(&tree_sitter_c::LANGUAGE.into())
            .map_err(|e| format!("Failed to load C grammar: {}", e))?;

        let mut cpp_parser = tree_sitter::Parser::new();
        cpp_parser
            .set_language(&tree_sitter_cpp::LANGUAGE.into())
            .map_err(|e| format!("Failed to load C++ grammar: {}", e))?;

        Ok(Self {
            rust_parser,
            ts_parser,
            python_parser,
            go_parser,
            c_parser,
            cpp_parser,
            cache: HashMap::new(),
        })
    }

    /// Parse `content` under a wall-clock budget.
    ///
    /// tree-sitter 0.25 removed `Parser::set_timeout_micros`; cancellation is
    /// now a progress callback that returns `ControlFlow::Break`. A cancelled
    /// parse leaves the parser part-way through the previous input, and the
    /// next `parse` on that parser would RESUME from where it stopped rather
    /// than starting fresh — so a `None` result resets the parser before it is
    /// returned. Without that, a budget expiry silently corrupts the parse of
    /// whatever file is indexed next.
    fn parse_budgeted(
        parser: &mut tree_sitter::Parser,
        content: &str,
        old_tree: Option<&tree_sitter::Tree>,
        budget: Duration,
    ) -> Option<tree_sitter::Tree> {
        let deadline = Instant::now() + budget;
        // The closure has to outlive `options`, which borrows it, and
        // `progress_callback` consumes the `ParseOptions` it is called on.
        let mut progress = |_state: &tree_sitter::ParseState| {
            if Instant::now() >= deadline {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        };
        let options = tree_sitter::ParseOptions::new().progress_callback(&mut progress);

        let bytes = content.as_bytes();
        let mut reader = |offset: usize, _pos: tree_sitter::Point| -> &[u8] {
            if offset >= bytes.len() {
                &[]
            } else {
                &bytes[offset..]
            }
        };

        let tree = parser.parse_with_options(&mut reader, old_tree, Some(options));
        if tree.is_none() {
            // Cancelled mid-parse: drop the partial state so the next call to
            // this parser starts from byte zero of a new document.
            parser.reset();
        }
        tree
    }

    pub fn parse_file(&mut self, path: &Path, content: &str) -> ParsedFile {
        let filename = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let language = language_for_path(path);
        let Some(parser) = self.parser_for(language) else {
            return super::parser::parse_file(path, content);
        };
        let tree = match Self::parse_budgeted(
            parser,
            content,
            None,
            Duration::from_micros(COLD_PARSE_TIMEOUT_MICROS),
        ) {
            Some(t) => t,
            None => return super::parser::parse_file(path, content),
        };
        let parsed = build_parsed_file(&tree, content, filename, language);
        self.insert_cache(path, content, tree);
        parsed
    }

    /// Budgeted incremental re-parse. When a previous tree is cached for this
    /// path, the tree is edited to match the new content and re-parsed within
    /// a short time budget. If the budget expires, `Err(PendingParse)` is
    /// returned so the caller can finish the parse on a background thread.
    #[allow(clippy::result_large_err)]
    pub fn parse_file_incremental(
        &mut self,
        path: &Path,
        content: &str,
        version: (u64, u64),
    ) -> Result<ParsedFile, PendingParse> {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let language = language_for_path(path);

        enum CachePlan {
            Incremental {
                tree: tree_sitter::Tree,
                edit: tree_sitter::InputEdit,
            },
            Cold,
        }
        let plan = match self.cache.get(path) {
            Some(cached) if cached.hash == hash_content(content) && cached.content == content => {
                return Ok(build_parsed_file(
                    &cached.tree,
                    content,
                    &filename,
                    language,
                ));
            }
            Some(cached) => {
                let tree = cached.tree.clone();
                let edit = compute_edit(&cached.content, content);
                CachePlan::Incremental { tree, edit }
            }
            None => CachePlan::Cold,
        };

        let Some(parser) = self.parser_for(language) else {
            return Ok(super::parser::parse_file(path, content));
        };

        match plan {
            CachePlan::Incremental { mut tree, edit } => {
                tree.edit(&edit);
                if let Some(new_tree) = Self::parse_budgeted(
                    parser,
                    content,
                    Some(&tree),
                    Duration::from_micros(INCREMENTAL_BUDGET_MICROS),
                ) {
                    let parsed = build_parsed_file(&new_tree, content, &filename, language);
                    self.insert_cache(path, content, new_tree);
                    return Ok(parsed);
                }
                // Budget expired: hand the edited tree to the background path.
                self.cache.remove(path);
                Err(PendingParse {
                    path: path.to_path_buf(),
                    content: content.to_string(),
                    version,
                    tree,
                    filename,
                    language: language.to_string(),
                })
            }
            CachePlan::Cold => {
                let tree = match Self::parse_budgeted(
                    parser,
                    content,
                    None,
                    Duration::from_micros(COLD_PARSE_TIMEOUT_MICROS),
                ) {
                    Some(t) => t,
                    None => return Ok(super::parser::parse_file(path, content)),
                };
                let parsed = build_parsed_file(&tree, content, &filename, language);
                self.insert_cache(path, content, tree);
                Ok(parsed)
            }
        }
    }

    /// Finish a budget-expired parse on a background thread. The fresh parser
    /// runs without a budget; the result is version-gated by the caller.
    pub fn spawn_parse(
        pending: PendingParse,
    ) -> std::sync::mpsc::Receiver<Result<ParseResult, String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut parser = match TsParser::new() {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let Some(active) = parser.parser_for(&pending.language) else {
                let _ = tx.send(Err(format!("No grammar for {}", pending.language)));
                return;
            };
            // The tree handed over is already edited to match `content`.
            let tree = match active.parse(&pending.content, Some(&pending.tree)) {
                Some(t) => t,
                None => {
                    let _ = tx.send(Err("Background re-parse failed".to_string()));
                    return;
                }
            };
            let parsed = build_parsed_file(
                &tree,
                &pending.content,
                &pending.filename,
                &pending.language,
            );
            let _ = tx.send(Ok(ParseResult {
                path: pending.path,
                version: pending.version,
                content: pending.content,
                tree,
                parsed,
            }));
        });
        rx
    }

    /// Re-seed the cache with a background parse result.
    pub fn store_parse_result(&mut self, result: &ParseResult) {
        self.insert_cache(&result.path, &result.content, result.tree.clone());
    }

    fn parser_for(&mut self, language: &str) -> Option<&mut tree_sitter::Parser> {
        match language {
            "rust" => Some(&mut self.rust_parser),
            "typescript" | "javascript" => Some(&mut self.ts_parser),
            "python" => Some(&mut self.python_parser),
            "go" => Some(&mut self.go_parser),
            "c" => Some(&mut self.c_parser),
            "cpp" => Some(&mut self.cpp_parser),
            _ => None,
        }
    }

    fn insert_cache(&mut self, path: &Path, content: &str, tree: tree_sitter::Tree) {
        let hash = hash_content(content);
        self.cache.insert(
            path.to_path_buf(),
            CachedTree {
                tree,
                content: content.to_string(),
                hash,
            },
        );
        while self.cache.len() > CACHE_MAX_ENTRIES {
            if let Some(oldest) = self.cache.keys().next().cloned() {
                self.cache.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

/// An incremental parse that ran out of budget, with everything needed to
/// finish it on a background thread.
#[derive(Debug)]
pub struct PendingParse {
    pub path: PathBuf,
    pub content: String,
    /// File metadata captured at call time; background results are discarded
    /// if the file no longer matches when the parse finishes.
    pub version: (u64, u64),
    tree: tree_sitter::Tree,
    filename: String,
    language: String,
}

/// The outcome of a background parse, ready to be cached and consumed.
pub struct ParseResult {
    pub path: PathBuf,
    pub version: (u64, u64),
    pub content: String,
    pub parsed: ParsedFile,
    tree: tree_sitter::Tree,
}

fn language_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "hpp" | "cc" | "cxx" | "hh" => "cpp",
        _ => "text",
    }
}

fn hash_content(content: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

/// Compute the edit that turns `old` into `new` from their common prefix and
/// suffix, in both byte offsets and row/column coordinates.
fn compute_edit(old: &str, new: &str) -> tree_sitter::InputEdit {
    let old_bytes = old.as_bytes();
    let new_bytes = new.as_bytes();
    let mut start = 0;
    while start < old_bytes.len() && start < new_bytes.len() && old_bytes[start] == new_bytes[start]
    {
        start += 1;
    }
    let old_tail = old_bytes.len().saturating_sub(start);
    let new_tail = new_bytes.len().saturating_sub(start);
    let mut suffix = 0;
    while suffix < old_tail
        && suffix < new_tail
        && old_bytes[old_bytes.len() - 1 - suffix] == new_bytes[new_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_end = old_bytes.len() - suffix;
    let new_end = new_bytes.len() - suffix;
    tree_sitter::InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: byte_position(old, start),
        old_end_position: byte_position(old, old_end),
        new_end_position: byte_position(new, new_end),
    }
}

fn byte_position(content: &str, byte_index: usize) -> tree_sitter::Point {
    let mut row = 0;
    let mut column = 0;
    for byte in content.bytes().take(byte_index) {
        if byte == b'\n' {
            row += 1;
            column = 0;
        } else {
            column += 1;
        }
    }
    tree_sitter::Point { row, column }
}

fn build_parsed_file(
    tree: &tree_sitter::Tree,
    content: &str,
    filename: &str,
    language: &str,
) -> ParsedFile {
    let root = tree.root_node();
    let mut symbols = Vec::new();
    let mut imports = Vec::new();

    extract_nodes(root, content, language, &mut symbols, &mut imports);

    // `impl_item` extraction deliberately visits methods as children. Remove
    // duplicate discoveries while preserving source order.
    symbols.sort_by_key(|s| (s.line, s.col, s.end_line, s.end_col));
    symbols.dedup_by(|a, b| {
        a.name == b.name
            && a.kind == b.kind
            && a.line == b.line
            && a.col == b.col
            && a.container == b.container
    });
    imports.sort_by(|a, b| (&a.source, &a.name).cmp(&(&b.source, &b.name)));
    imports.dedup_by(|a, b| a.source == b.source && a.name == b.name);

    let summary = build_summary(filename, language, &symbols, &imports);

    ParsedFile {
        language: language.to_string(),
        symbols,
        imports,
        summary,
    }
}

fn extract_nodes(
    node: tree_sitter::Node,
    source: &str,
    language: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let _kind = node.kind();
    let _start = node.start_position();
    let _end = node.end_position();

    match language {
        "rust" => extract_rust_node(node, source, symbols, imports),
        "typescript" | "javascript" => extract_ts_node(node, source, symbols, imports),
        "python" => extract_python_node(node, source, symbols, imports),
        "go" => extract_go_node(node, source, symbols, imports),
        "c" => extract_c_node(node, source, symbols, imports),
        "cpp" => extract_cpp_node(node, source, symbols, imports),
        _ => {}
    }

    // Recurse into children
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            extract_nodes(child, source, language, symbols, imports);
        }
    }
}

fn extract_rust_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();
    let name = node.utf8_text(source.as_bytes()).unwrap_or("");

    match node.kind() {
        "function_item" | "function_signature_item" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let fn_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: fn_name.to_string(),
                    kind: "function".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: node.kind().to_string(),
                    container: None,
                });
            }
        }
        "struct_item" | "enum_item" | "trait_item" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let item_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                let kind = match node.kind() {
                    "struct_item" => "struct",
                    "enum_item" => "enum",
                    "trait_item" => "trait",
                    _ => "unknown",
                };
                symbols.push(ParsedSymbol {
                    name: item_name.to_string(),
                    kind: kind.to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: node.kind().to_string(),
                    container: None,
                });
            }
        }
        "impl_item" => {
            // Methods inside impl blocks
            if let Some(type_node) = node.child_by_field_name("type") {
                let container = type_node
                    .utf8_text(source.as_bytes())
                    .unwrap_or("")
                    .to_string();
                for i in 0..node.child_count() {
                    if let Some(child) = node.child(i) {
                        if child.kind() == "function_item" {
                            if let Some(name_node) = child.child_by_field_name("name") {
                                let fn_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                                let cs = child.start_position();
                                let ce = child.end_position();
                                symbols.push(ParsedSymbol {
                                    name: fn_name.to_string(),
                                    kind: "method".to_string(),
                                    line: cs.row + 1,
                                    col: cs.column + 1,
                                    end_line: ce.row + 1,
                                    end_col: ce.column + 1,
                                    ast_kind: "function_item".to_string(),
                                    container: Some(container.clone()),
                                });
                            }
                        }
                    }
                }
            }
        }
        "use_declaration" => {
            let use_str = name.to_string();
            imports.push(ParsedImport {
                source: use_str.clone(),
                name: use_str.split("::").last().unwrap_or(&use_str).to_string(),
            });
        }
        "mod_item" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let mod_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: mod_name.to_string(),
                    kind: "module".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "mod_item".to_string(),
                    container: None,
                });
            }
        }
        _ => {}
    }
}

fn extract_ts_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();

    match node.kind() {
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let fn_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: fn_name.to_string(),
                    kind: "function".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "function_declaration".to_string(),
                    container: None,
                });
            }
        }
        "class_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let cls_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: cls_name.to_string(),
                    kind: "class".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "class_declaration".to_string(),
                    container: None,
                });
            }
        }
        "interface_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let iface_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: iface_name.to_string(),
                    kind: "interface".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "interface_declaration".to_string(),
                    container: None,
                });
            }
        }
        "import_statement" => {
            if let Some(source_node) = node.child_by_field_name("source") {
                let src = source_node.utf8_text(source.as_bytes()).unwrap_or("");
                let clean = src.trim_matches(|c| c == '\'' || c == '"' || c == '`');
                // Keep the complete module specifier. The indexer resolves only
                // relative specifiers to an exact workspace file path; reducing it
                // to a basename conflates unrelated `index`/`utils` modules.
                let module = clean.rsplit('/').next().unwrap_or(clean);
                let statement = node.utf8_text(source.as_bytes()).unwrap_or("");
                let before_from = statement.split(" from ").next().unwrap_or(statement);
                let mut found_named_binding = false;
                let default_binding = before_from
                    .strip_prefix("import")
                    .unwrap_or("")
                    .trim()
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim();
                if !default_binding.is_empty()
                    && !default_binding.starts_with('{')
                    && !default_binding.starts_with('*')
                {
                    imports.push(ParsedImport {
                        source: clean.to_string(),
                        name: default_binding.to_string(),
                    });
                    found_named_binding = true;
                }
                if let Some(open) = before_from.find('{') {
                    if let Some(close) = before_from[open + 1..].find('}') {
                        for binding in before_from[open + 1..open + 1 + close].split(',') {
                            let binding = binding.trim().trim_start_matches("type ").trim();
                            let exported = binding.split_whitespace().next().unwrap_or("");
                            if !exported.is_empty() {
                                imports.push(ParsedImport {
                                    source: clean.to_string(),
                                    name: exported.to_string(),
                                });
                                found_named_binding = true;
                            }
                        }
                    }
                }
                // Keep side-effect/default imports in the index as module-level
                // information even when no exported symbol can be identified.
                if !found_named_binding {
                    imports.push(ParsedImport {
                        source: clean.to_string(),
                        name: module.to_string(),
                    });
                }
            }
        }
        "variable_declaration" => {
            // Arrow functions assigned to const: `const X = () => {}`
            if let Some(declarator) = node.child(0) {
                if let Some(name_node) = declarator.child_by_field_name("name") {
                    let var_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                    if let Some(value) = declarator.child_by_field_name("value") {
                        if value.kind() == "arrow_function" {
                            let is_hook = var_name.starts_with("use");
                            let is_component =
                                var_name.chars().next().is_some_and(|c| c.is_uppercase());
                            let kind = if is_hook {
                                "hook"
                            } else if is_component {
                                "component"
                            } else {
                                "function"
                            };
                            symbols.push(ParsedSymbol {
                                name: var_name.to_string(),
                                kind: kind.to_string(),
                                line: start.row + 1,
                                col: start.column + 1,
                                end_line: end.row + 1,
                                end_col: end.column + 1,
                                ast_kind: "variable_declaration".to_string(),
                                container: None,
                            });
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn extract_python_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();

    match node.kind() {
        "function_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let fn_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: fn_name.to_string(),
                    kind: "function".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "function_definition".to_string(),
                    container: None,
                });
            }
        }
        "class_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let cls_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: cls_name.to_string(),
                    kind: "class".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "class_definition".to_string(),
                    container: None,
                });
            }
        }
        "import_statement" | "import_from_statement" => {
            let name = node.utf8_text(source.as_bytes()).unwrap_or("");
            imports.push(ParsedImport {
                source: name.to_string(),
                name: name.to_string(),
            });
        }
        _ => {}
    }
}

fn extract_go_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();

    match node.kind() {
        "function_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let fn_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: fn_name.to_string(),
                    kind: "function".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: "function_declaration".to_string(),
                    container: None,
                });
            }
        }
        "type_declaration" => {
            if let Some(spec_node) = node.child(0) {
                if let Some(name_node) = spec_node.child_by_field_name("name") {
                    let type_name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                    let kind = if spec_node.kind() == "struct_type" {
                        "struct"
                    } else {
                        "interface"
                    };
                    symbols.push(ParsedSymbol {
                        name: type_name.to_string(),
                        kind: kind.to_string(),
                        line: start.row + 1,
                        col: start.column + 1,
                        end_line: end.row + 1,
                        end_col: end.column + 1,
                        ast_kind: "type_declaration".to_string(),
                        container: None,
                    });
                }
            }
        }
        "import_declaration" => {
            let text = node.utf8_text(source.as_bytes()).unwrap_or("");
            imports.push(ParsedImport {
                source: text.to_string(),
                name: text.to_string(),
            });
        }
        _ => {}
    }
}

fn extract_c_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();

    match node.kind() {
        "function_definition" | "declaration" => {
            if let Some(declarator) = node.child_by_field_name("declarator") {
                let fn_name = declarator.utf8_text(source.as_bytes()).unwrap_or("");
                if !fn_name.is_empty() {
                    let kind = if node.kind() == "function_definition" {
                        "function"
                    } else {
                        "declaration"
                    };
                    symbols.push(ParsedSymbol {
                        name: fn_name.to_string(),
                        kind: kind.to_string(),
                        line: start.row + 1,
                        col: start.column + 1,
                        end_line: end.row + 1,
                        end_col: end.column + 1,
                        ast_kind: node.kind().to_string(),
                        container: None,
                    });
                }
            }
        }
        "struct_specifier" | "union_specifier" | "enum_specifier" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: node.kind().replace("_specifier", ""),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: node.kind().to_string(),
                    container: None,
                });
            }
        }
        "preproc_include" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                let inc_path = path_node.utf8_text(source.as_bytes()).unwrap_or("");
                imports.push(ParsedImport {
                    source: inc_path.to_string(),
                    name: inc_path.to_string(),
                });
            }
        }
        _ => {}
    }
}

fn extract_cpp_node(
    node: tree_sitter::Node,
    source: &str,
    symbols: &mut Vec<ParsedSymbol>,
    imports: &mut Vec<ParsedImport>,
) {
    let start = node.start_position();
    let end = node.end_position();

    match node.kind() {
        "class_specifier" | "struct_specifier" | "namespace_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = name_node.utf8_text(source.as_bytes()).unwrap_or("");
                let kind = match node.kind() {
                    "class_specifier" => "class",
                    "struct_specifier" => "struct",
                    "namespace_definition" => "namespace",
                    _ => "structure",
                };
                symbols.push(ParsedSymbol {
                    name: name.to_string(),
                    kind: kind.to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: node.kind().to_string(),
                    container: None,
                });
            }
        }
        "function_definition" | "template_declaration" => {
            if let Some(declarator) = node.child_by_field_name("declarator") {
                let fn_name = declarator.utf8_text(source.as_bytes()).unwrap_or("");
                symbols.push(ParsedSymbol {
                    name: fn_name.to_string(),
                    kind: "function".to_string(),
                    line: start.row + 1,
                    col: start.column + 1,
                    end_line: end.row + 1,
                    end_col: end.column + 1,
                    ast_kind: node.kind().to_string(),
                    container: None,
                });
            }
        }
        "preproc_include" => {
            if let Some(path_node) = node.child_by_field_name("path") {
                let inc_path = path_node.utf8_text(source.as_bytes()).unwrap_or("");
                imports.push(ParsedImport {
                    source: inc_path.to_string(),
                    name: inc_path.to_string(),
                });
            }
        }
        _ => extract_c_node(node, source, symbols, imports),
    }
}

fn build_summary(
    filename: &str,
    language: &str,
    symbols: &[ParsedSymbol],
    imports: &[ParsedImport],
) -> String {
    let mut summary = format!("This is a {} file named '{}'.", language, filename);

    if !imports.is_empty() {
        let import_names: Vec<&str> = imports.iter().map(|i| i.name.as_str()).take(5).collect();
        summary.push_str(&format!(" It imports: {}.", import_names.join(", ")));
    }

    let defs_by_kind: std::collections::HashMap<&str, Vec<&str>> =
        symbols
            .iter()
            .fold(std::collections::HashMap::new(), |mut acc, s| {
                acc.entry(s.kind.as_str())
                    .or_default()
                    .push(s.name.as_str());
                acc
            });

    for (kind, names) in &defs_by_kind {
        summary.push_str(&format!(" It defines {}: {}.", kind, names.join(", ")));
    }

    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_incremental_reparse_preserves_symbols() {
        let mut parser = TsParser::new().unwrap();
        let path = Path::new("sample.ts");
        let original = "export function alpha(): number {\n  return 1;\n}\n\nexport function beta(): string {\n  return \"b\";\n}\n";
        let first = parser.parse_file(path, original);
        let first_names: Vec<&str> = first.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(first_names, vec!["alpha", "beta"]);

        let edited = "export function alpha(): number {\n  return 2;\n}\n\nexport function beta(): string {\n  return \"b\";\n}\n\nexport function gamma(): void {\n  console.log(\"g\");\n}\n";
        let second = parser
            .parse_file_incremental(path, edited, (edited.len() as u64, 1))
            .expect("incremental parse should succeed");
        let second_names: Vec<&str> = second.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(second_names, vec!["alpha", "beta", "gamma"]);

        let third = parser
            .parse_file_incremental(path, edited, (edited.len() as u64, 2))
            .expect("unchanged content should reuse the cache");
        let third_names: Vec<&str> = third.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(third_names, vec!["alpha", "beta", "gamma"]);
    }
}
