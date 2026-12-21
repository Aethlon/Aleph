use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::indexer::ignore_stack::IgnoreStack;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNode {
    pub name: String,
    pub absolute_path: String,
    pub is_dir: bool,
    pub children: Option<Vec<FileNode>>,
}

impl FileNode {
    /// Recursively collect the file tree.
    pub fn collect(dir: &str, expanded_paths: &HashSet<String>, is_root: bool) -> Vec<FileNode> {
        Self::collect_with_ignore(dir, expanded_paths, is_root, None, usize::MAX)
    }

    /// Recursively collect the file tree, additionally filtering entries via
    /// the given gitignore-aware ignore stack. `max_nodes` bounds the number
    /// of returned nodes so huge directories cannot stall the caller.
    pub fn collect_with_ignore(
        dir: &str,
        expanded_paths: &HashSet<String>,
        is_root: bool,
        ignore: Option<&IgnoreStack>,
        max_nodes: usize,
    ) -> Vec<FileNode> {
        let mut budget = max_nodes;
        Self::collect_budgeted(dir, expanded_paths, is_root, ignore, &mut budget)
    }

    fn collect_budgeted(
        dir: &str,
        expanded_paths: &HashSet<String>,
        is_root: bool,
        ignore: Option<&IgnoreStack>,
        budget: &mut usize,
    ) -> Vec<FileNode> {
        let Ok(read) = fs::read_dir(dir) else {
            return vec![];
        };

        let mut entries: Vec<(bool, String, String)> = read
            .flatten()
            .map(|e| {
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let name = e.file_name().to_string_lossy().into_owned();
                // Avoid double slashes if dir already ends with slash
                let trim_dir = dir.trim_end_matches('/');
                let trim_dir = trim_dir.trim_end_matches('\\');
                let abs = format!("{}/{}", trim_dir, name).replace('\\', "/");
                (is_dir, name, abs)
            })
            .filter(|(is_dir, name, abs)| {
                let name_lower = name.to_lowercase();
                let is_ignored_dir = matches!(
                    name_lower.as_str(),
                    "target"
                        | "node_modules"
                        | "dist"
                        | "build"
                        | "bin"
                        | "obj"
                        | "venv"
                        | ".venv"
                        | ".cargo"
                        | "vendor"
                        | ".git"
                        | ".haru"
                        | ".next"
                        | ".cache"
                        | ".turbo"
                        | "__pycache__"
                );
                if is_ignored_dir {
                    return false;
                }
                if let Some(stack) = ignore {
                    if stack.is_ignored_typed(Path::new(abs), *is_dir) {
                        return false;
                    }
                }
                // Hide dotfiles except .git at the root
                !(name.starts_with('.') && !(is_root && name == ".git"))
            })
            .collect();

        // Sort: directories first, then alphabetical
        entries.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

        entries
            .into_iter()
            .filter_map(|(is_dir, name, absolute_path)| {
                if *budget == 0 {
                    return None;
                }
                *budget -= 1;

                let children = if is_dir && expanded_paths.contains(&absolute_path) {
                    Some(Self::collect_budgeted(
                        &absolute_path,
                        expanded_paths,
                        false,
                        ignore,
                        budget,
                    ))
                } else {
                    None
                };

                Some(FileNode {
                    name,
                    absolute_path,
                    is_dir,
                    children,
                })
            })
            .collect()
    }

    /// Flattens the tree into a list of references with their depth.
    pub fn flatten<'a>(nodes: &'a [FileNode], depth: usize, out: &mut Vec<(&'a FileNode, usize)>) {
        for node in nodes {
            out.push((node, depth));
            if let Some(children) = &node.children {
                Self::flatten(children, depth + 1, out);
            }
        }
    }
}
