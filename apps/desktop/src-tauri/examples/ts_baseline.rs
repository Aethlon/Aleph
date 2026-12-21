//! Dump the set of tree-sitter node kinds and field names per language, so a
//! grammar upgrade can be diffed for *semantic* loss rather than guessed at.
//!
//! Grammar internals are free to change between releases, so an AST-level diff
//! is only a headline. This tool exists to produce the raw material for that
//! diff: it walks real files from the workspace and records which node kinds
//! and which `child_by_field_name` field names the current grammar actually
//! exposes. Run it before and after an upgrade and compare the two sets.
//!
//!     cargo run --example ts_baseline -- <out.json> <dir>...
//!
//! Compiles unchanged on tree-sitter 0.22 and 0.27: every API it touches
//! (`Parser::parse`, `Tree::root_node`, `Node::{kind, child_count, child,
//! child_by_field_name, field_name_for_child}`) is stable across both.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

#[derive(Serialize)]
struct Baseline {
    /// `tree-sitter` core version this dump was produced with.
    tree_sitter: &'static str,
    /// language id -> the node kinds observed.
    kinds: BTreeMap<String, BTreeSet<String>>,
    /// language id -> the `child_by_field_name` names observed.
    fields: BTreeMap<String, BTreeSet<String>>,
    /// language id -> how many files were successfully parsed.
    files: BTreeMap<String, usize>,
    /// language id -> files that failed to parse at all.
    failed: BTreeMap<String, usize>,
    /// language id -> mean node count per file (a cheap volume proxy).
    node_counts: BTreeMap<String, f64>,
}

struct Lang {
    id: &'static str,
    exts: &'static [&'static str],
    language: tree_sitter::Language,
}

fn languages() -> Vec<Lang> {
    vec![
        Lang {
            id: "rust",
            exts: &["rs"],
            language: tree_sitter_rust::LANGUAGE.into(),
        },
        Lang {
            id: "typescript",
            exts: &["ts", "tsx"],
            language: tree_sitter_typescript::LANGUAGE_TSX.into(),
        },
        Lang {
            id: "python",
            exts: &["py"],
            language: tree_sitter_python::LANGUAGE.into(),
        },
        Lang {
            id: "go",
            exts: &["go"],
            language: tree_sitter_go::LANGUAGE.into(),
        },
        Lang {
            id: "c",
            exts: &["c", "h"],
            language: tree_sitter_c::LANGUAGE.into(),
        },
        Lang {
            id: "cpp",
            exts: &["cpp", "cc", "cxx", "hpp", "hxx"],
            language: tree_sitter_cpp::LANGUAGE.into(),
        },
    ]
}

/// Directories that are never source: walking them would measure vendored and
/// generated code rather than the workspace's own grammar surface.
fn skip_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "target_cli"
            | "dist"
            | "dist-release"
            | ".haru"
            | "vendor"
            | "__pycache__"
            | ".venv"
            | "venv"
            | "build"
    )
}

fn collect_files(root: &Path, exts: &[&str], out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if !skip_dir(&name) {
                collect_files(&path, exts, out, depth + 1);
            }
            continue;
        }
        let matches_ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| exts.contains(&e.to_lowercase().as_str()))
            .unwrap_or(false);
        if matches_ext {
            out.push(path);
        }
    }
}

/// Record every distinct node kind and field name in the tree, plus the field
/// name attached to each child slot so a renamed field shows up as a diff even
/// when the node kind itself is unchanged.
fn walk(
    node: tree_sitter::Node,
    kinds: &mut BTreeSet<String>,
    fields: &mut BTreeSet<String>,
    count: &mut usize,
) {
    *count += 1;
    kinds.insert(node.kind().to_string());
    for i in 0..node.child_count() {
        if let Some(name) = node.field_name_for_child(i) {
            fields.insert(name.to_string());
        }
        if let Some(child) = node.child(i) {
            walk(child, kinds, fields, count);
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out_path = args.next().unwrap_or_else(|| {
        eprintln!("usage: ts_baseline <out.json> <dir>...");
        std::process::exit(2);
    });
    let roots: Vec<PathBuf> = args.map(PathBuf::from).collect();
    if roots.is_empty() {
        eprintln!("usage: ts_baseline <out.json> <dir>...");
        std::process::exit(2);
    }

    let mut baseline = Baseline {
        tree_sitter: "unknown",
        kinds: BTreeMap::new(),
        fields: BTreeMap::new(),
        files: BTreeMap::new(),
        failed: BTreeMap::new(),
        node_counts: BTreeMap::new(),
    };

    for lang in languages() {
        let mut files = Vec::new();
        for root in &roots {
            collect_files(root, lang.exts, &mut files, 0);
        }

        let mut parser = tree_sitter::Parser::new();
        if parser.set_language(&lang.language).is_err() {
            eprintln!("[{}] could not load grammar, skipping", lang.id);
            continue;
        }

        let mut kinds = BTreeSet::new();
        let mut fields = BTreeSet::new();
        let (mut ok, mut failed, mut nodes) = (0usize, 0usize, 0usize);

        for path in &files {
            let Ok(content) = std::fs::read_to_string(path) else {
                continue;
            };
            let Some(tree) = parser.parse(&content, None) else {
                failed += 1;
                continue;
            };
            let mut count = 0usize;
            walk(tree.root_node(), &mut kinds, &mut fields, &mut count);
            nodes += count;
            ok += 1;
        }

        eprintln!(
            "[{}] {} files ({} failed), {} node kinds, {} fields",
            lang.id,
            ok,
            failed,
            kinds.len(),
            fields.len()
        );
        baseline.kinds.insert(lang.id.to_string(), kinds);
        baseline.fields.insert(lang.id.to_string(), fields);
        baseline.files.insert(lang.id.to_string(), ok);
        baseline.failed.insert(lang.id.to_string(), failed);
        baseline.node_counts.insert(
            lang.id.to_string(),
            if ok == 0 {
                0.0
            } else {
                nodes as f64 / ok as f64
            },
        );
    }

    let json = serde_json::to_string_pretty(&baseline).expect("serialize baseline");
    std::fs::write(&out_path, json).expect("write baseline");
    eprintln!("wrote {}", out_path);
}
