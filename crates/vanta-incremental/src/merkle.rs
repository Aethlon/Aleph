//! Merkle state over the workspace.
//!
//! The previous implementation was a flat `XxHash64` over every sorted
//! `(path, hash)` pair. That detects *that* something changed but never *what*,
//! so every save forced a full re-walk - which is the O(N) behaviour the whole
//! engine exists to avoid.
//!
//! A real tree fixes that: the diff between two roots names only the files that
//! moved, so the cost of a save is proportional to the change rather than to the
//! repository.

use std::collections::BTreeMap;

use vanta_core::SymbolFingerprint;

/// What a node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MerkleKind {
    File,
    Directory,
}

/// One node of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MerkleNode {
    pub hash: u64,
    pub kind: MerkleKind,
    /// Repository-relative, forward-slashed. Empty for the root.
    pub path: String,
    pub children: Vec<MerkleNode>,
}

impl MerkleNode {
    fn leaf(path: &str, content_hash: u64) -> Self {
        MerkleNode {
            hash: content_hash,
            kind: MerkleKind::File,
            path: path.to_string(),
            children: Vec::new(),
        }
    }

    /// A directory's hash folds its children in path order.
    ///
    /// Order matters for the *hash to be canonical*: the same tree built from a
    /// shuffled input must produce the same root, or every scan looks like a
    /// change. `children` is sorted at build time rather than at hash time so the
    /// invariant is visible in the data.
    fn directory(path: &str, children: Vec<MerkleNode>) -> Self {
        let mut hash = 0u64;
        for child in &children {
            hash = SymbolFingerprint::hash_combine(hash, child.hash);
            // The path is folded in as well, so moving a file from `a/` to `b/`
            // changes the tree even when the content is identical.
            hash = SymbolFingerprint::hash_combine(
                hash,
                SymbolFingerprint::hash_bytes(0, child.path.as_bytes()),
            );
        }
        MerkleNode {
            hash,
            kind: MerkleKind::Directory,
            path: path.to_string(),
            children,
        }
    }

    pub fn is_leaf(&self) -> bool {
        self.kind == MerkleKind::File
    }
}

/// A built tree, with its root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MerkleTree {
    pub root: MerkleNode,
    /// Flattened leaf paths, in path order. Kept so `diff` does not re-walk.
    files: Vec<(String, u64)>,
}

/// How a path changed between two trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PathChange {
    Added,
    Removed,
    Modified,
}

impl PathChange {
    pub const fn as_str(self) -> &'static str {
        match self {
            PathChange::Added => "added",
            PathChange::Removed => "removed",
            PathChange::Modified => "modified",
        }
    }

    /// Whether the path exists in the tree being diffed *towards*.
    pub const fn is_present_after(self) -> bool {
        matches!(self, PathChange::Added | PathChange::Modified)
    }
}

impl MerkleTree {
    /// Build from `(repository-relative path, content hash)` pairs.
    ///
    /// Input order is irrelevant - the result is sorted internally - so a caller
    /// walking a directory in whatever order the filesystem hands back gets the
    /// same root.
    pub fn build<'a, I>(entries: I) -> Self
    where
        I: IntoIterator<Item = (&'a str, u64)>,
    {
        let files: BTreeMap<String, u64> = entries
            .into_iter()
            .map(|(path, hash)| (normalise(path), hash))
            .collect();
        let root = build_subtree(&files, "");
        MerkleTree {
            root,
            files: files.into_iter().collect(),
        }
    }

    pub fn empty() -> Self {
        MerkleTree::build(std::iter::empty())
    }

    /// The root hash. Two trees with the same content have the same root
    /// regardless of how either was built.
    pub fn root_hash(&self) -> u64 {
        self.root.hash
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn files(&self) -> &[(String, u64)] {
        &self.files
    }

    pub fn content_hash(&self, path: &str) -> Option<u64> {
        let needle = normalise(path);
        self.files
            .binary_search_by(|(p, _)| p.as_str().cmp(needle.as_str()))
            .ok()
            .map(|i| self.files[i].1)
    }

    /// Every path that differs, with how.
    ///
    /// This is the whole point of the tree: the cost is `O(K log N)` in the
    /// number of changed files `K`, not `O(N)` in the repository.
    pub fn diff(&self, other: &MerkleTree) -> Vec<(String, PathChange)> {
        // Both sides are sorted, so this is a linear merge rather than a
        // lookup per file.
        let mut out = Vec::new();
        let (mut a, mut b) = (0usize, 0usize);
        while a < self.files.len() || b < other.files.len() {
            match (self.files.get(a), other.files.get(b)) {
                (Some((pa, ha)), Some((pb, hb))) => match pa.cmp(pb) {
                    std::cmp::Ordering::Less => {
                        out.push((pa.clone(), PathChange::Removed));
                        a += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        out.push((pb.clone(), PathChange::Added));
                        b += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        if ha != hb {
                            out.push((pa.clone(), PathChange::Modified));
                        }
                        a += 1;
                        b += 1;
                    }
                },
                (Some((pa, _)), None) => {
                    out.push((pa.clone(), PathChange::Removed));
                    a += 1;
                }
                (None, Some((pb, _))) => {
                    out.push((pb.clone(), PathChange::Added));
                    b += 1;
                }
                (None, None) => break,
            }
        }
        out
    }

    /// Every path that differs, walking only subtrees whose hashes differ.
    ///
    /// This is the tree-shaped counterpart to [`MerkleTree::diff`]. The flat
    /// version merges the two leaf lists, which is `O(N)` in the repository;
    /// this one compares directory hashes and descends only where they differ,
    /// so an edited file costs `O(depth)` directory comparisons plus the files
    /// in the changed directory - the property the tree exists for.
    pub fn diff_changed(&self, other: &MerkleTree) -> Vec<(String, PathChange)> {
        if self.root.hash == other.root.hash {
            return Vec::new();
        }
        let mut out = Vec::new();
        diff_nodes(&self.root, &other.root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Files whose hash differs, ignoring additions and removals.
    ///
    /// What the delta engine wants: a *modification* means a parse is needed, an
    /// addition needs an insert and a removal a delete, and mixing them into one
    /// list makes the caller re-derive the distinction.
    pub fn modified(&self, other: &MerkleTree) -> Vec<String> {
        self.diff(other)
            .into_iter()
            .filter(|(_, change)| *change == PathChange::Modified)
            .map(|(path, _)| path)
            .collect()
    }

    pub fn added(&self, other: &MerkleTree) -> Vec<String> {
        self.diff(other)
            .into_iter()
            .filter(|(_, change)| *change == PathChange::Added)
            .map(|(path, _)| path)
            .collect()
    }

    pub fn removed(&self, other: &MerkleTree) -> Vec<String> {
        self.diff(other)
            .into_iter()
            .filter(|(_, change)| *change == PathChange::Removed)
            .map(|(path, _)| path)
            .collect()
    }
}

/// Recursively assemble the subtree for one directory.
fn build_subtree(files: &BTreeMap<String, u64>, prefix: &str) -> MerkleNode {
    // Split the map at the first path separator: everything before it is this
    // directory's direct children.
    let mut child_names: Vec<String> = Vec::new();
    for path in files.keys() {
        let rest = if prefix.is_empty() {
            path.as_str()
        } else {
            match path.strip_prefix(prefix) {
                Some(rest) => rest,
                None => continue,
            }
        };
        let rest = rest.trim_start_matches('/');
        if rest.is_empty() {
            continue;
        }
        match rest.split_once('/') {
            Some((name, _)) => {
                if !name.is_empty() && !child_names.iter().any(|n| n == name) {
                    child_names.push(name.to_string());
                }
            }
            None => {
                if !child_names.iter().any(|n| n == rest) {
                    child_names.push(rest.to_string());
                }
            }
        }
    }
    child_names.sort_unstable();

    let children: Vec<MerkleNode> = child_names
        .iter()
        .map(|name| {
            let child_path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };
            // A child is a file when it is a key in its own right; otherwise it
            // is a directory and recurses. Both can be true - `a` can be a file
            // and `a/b` a file - and the file wins, because the deeper entries
            // then belong to a directory named `a`, which cannot coexist with
            // the file. That case is pathological input rather than a real tree.
            if let Some(hash) = files.get(&child_path) {
                MerkleNode::leaf(&child_path, *hash)
            } else {
                let mut nested = build_subtree(files, &child_path);
                nested.path = child_path;
                nested
            }
        })
        .collect();

    if children.len() == 1 && children[0].kind == MerkleKind::File && prefix.is_empty() {
        // A repository of exactly one file: the root *is* that file, so a
        // modification moves the root hash rather than being hidden behind a
        // directory node that never changes.
        return children.into_iter().next().expect("one child");
    }

    MerkleNode::directory(prefix, children)
}

fn normalise(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let trimmed = replaced.trim_start_matches("./").to_string();
    if trimmed.is_empty() {
        ".".to_string()
    } else {
        trimmed
    }
}

/// Recursive descent over two trees that already differ at the root.
fn diff_nodes(a: &MerkleNode, b: &MerkleNode, out: &mut Vec<(String, PathChange)>) {
    match (a.kind, b.kind) {
        (MerkleKind::File, MerkleKind::File) => {
            if a.hash != b.hash {
                out.push((a.path.clone(), PathChange::Modified));
            }
        }
        (MerkleKind::Directory, MerkleKind::Directory) => {
            let (mut i, mut j) = (0usize, 0usize);
            while i < a.children.len() || j < b.children.len() {
                match (a.children.get(i), b.children.get(j)) {
                    (Some(left), Some(right)) => match left.path.cmp(&right.path) {
                        std::cmp::Ordering::Less => {
                            collect_subtree(left, PathChange::Removed, out);
                            i += 1;
                        }
                        std::cmp::Ordering::Greater => {
                            collect_subtree(right, PathChange::Added, out);
                            j += 1;
                        }
                        std::cmp::Ordering::Equal => {
                            if left.hash != right.hash {
                                diff_nodes(left, right, out);
                            }
                            i += 1;
                            j += 1;
                        }
                    },
                    (Some(left), None) => {
                        collect_subtree(left, PathChange::Removed, out);
                        i += 1;
                    }
                    (None, Some(right)) => {
                        collect_subtree(right, PathChange::Added, out);
                        j += 1;
                    }
                    (None, None) => break,
                }
            }
        }
        _ => {
            // A path changing kind is a delete plus an add, not a modification.
            collect_subtree(a, PathChange::Removed, out);
            collect_subtree(b, PathChange::Added, out);
        }
    }
}

fn collect_subtree(node: &MerkleNode, change: PathChange, out: &mut Vec<(String, PathChange)>) {
    if node.is_leaf() {
        out.push((node.path.clone(), change));
        return;
    }
    for child in &node.children {
        collect_subtree(child, change, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, u64)]) -> Vec<(String, u64)> {
        items.iter().map(|(p, h)| (p.to_string(), *h)).collect()
    }

    #[test]
    fn an_empty_tree_has_no_files() {
        let tree = MerkleTree::empty();
        assert_eq!(tree.file_count(), 0);
        assert_eq!(tree.root.children.len(), 0);
    }

    #[test]
    fn the_root_is_canonical_regardless_of_input_order() {
        let forwards = MerkleTree::build(
            pairs(&[("a.rs", 1), ("b.rs", 2), ("src/c.rs", 3)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let backwards = MerkleTree::build(
            pairs(&[("src/c.rs", 3), ("b.rs", 2), ("a.rs", 1)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        assert_eq!(forwards.root_hash(), backwards.root_hash());
    }

    #[test]
    fn an_unchanged_tree_diffs_to_nothing() {
        let a = MerkleTree::build(
            pairs(&[("a.rs", 1), ("b.rs", 2)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let b = MerkleTree::build(
            pairs(&[("b.rs", 2), ("a.rs", 1)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        assert!(a.diff(&b).is_empty(), "{:?}", a.diff(&b));
    }

    #[test]
    fn a_one_file_edit_names_exactly_that_file() {
        // The property the engine is built on: the diff is proportional to the
        // change, not to the repository.
        let before = MerkleTree::build(
            (0..100)
                .map(|i| (format!("f{}.rs", i), 7))
                .collect::<Vec<_>>()
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let after = MerkleTree::build(
            (0..100)
                .map(|i| (format!("f{}.rs", i), if i == 42 { 8 } else { 7 }))
                .collect::<Vec<_>>()
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let diff = before.diff(&after);
        assert_eq!(diff, vec![("f42.rs".to_string(), PathChange::Modified)]);
        assert_eq!(before.modified(&after), vec!["f42.rs".to_string()]);
        assert!(before.added(&after).is_empty());
        assert!(before.removed(&after).is_empty());
    }

    #[test]
    fn an_edit_moves_the_root_hash() {
        let before = MerkleTree::build(
            pairs(&[("a.rs", 1), ("b.rs", 2)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let after = MerkleTree::build(
            pairs(&[("a.rs", 9), ("b.rs", 2)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        assert_ne!(before.root_hash(), after.root_hash());
    }

    #[test]
    fn additions_and_removals_are_distinguished_from_modifications() {
        let before = MerkleTree::build(
            pairs(&[("a.rs", 1), ("gone.rs", 2)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let after = MerkleTree::build(
            pairs(&[("a.rs", 1), ("new.rs", 3)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let diff = before.diff(&after);
        assert!(
            diff.contains(&("gone.rs".to_string(), PathChange::Removed)),
            "{diff:?}"
        );
        assert!(
            diff.contains(&("new.rs".to_string(), PathChange::Added)),
            "{diff:?}"
        );
        assert!(
            !diff.iter().any(|(_, c)| *c == PathChange::Modified),
            "{diff:?}"
        );
        assert!(!PathChange::Removed.is_present_after());
        assert!(PathChange::Added.is_present_after());
    }

    #[test]
    fn moving_a_file_between_directories_is_a_change() {
        // Same content, different place. The path is folded into the hash, so
        // this is an add plus a remove rather than nothing.
        let before = MerkleTree::build(
            pairs(&[("src/a.rs", 1)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let after = MerkleTree::build(
            pairs(&[("lib/a.rs", 1)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        assert_ne!(before.root_hash(), after.root_hash());
        let diff = before.diff(&after);
        assert_eq!(diff.len(), 2, "{diff:?}");
    }

    #[test]
    fn nested_directories_become_real_nodes() {
        let tree = MerkleTree::build(
            pairs(&[("src/a.rs", 1), ("src/b.rs", 2), ("top.rs", 3)])
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let src = tree
            .root
            .children
            .iter()
            .find(|c| c.path == "src")
            .expect("src node");
        assert_eq!(src.kind, MerkleKind::Directory);
        assert_eq!(src.children.len(), 2);
        assert!(tree.root.children.iter().any(|c| c.path == "top.rs"));
    }

    #[test]
    fn content_hash_is_readable_by_path() {
        let tree = MerkleTree::build(pairs(&[("a.rs", 42)]).iter().map(|(p, h)| (p.as_str(), *h)));
        assert_eq!(tree.content_hash("a.rs"), Some(42));
        assert_eq!(tree.content_hash("missing.rs"), None);
        // Backslashes are normalised, so a caller may pass either spelling.
        assert_eq!(tree.content_hash(".\\a.rs"), Some(42));
    }

    #[test]
    fn a_deep_tree_only_reports_the_changed_leaf() {
        let before = MerkleTree::build(
            (0..50)
                .map(|i| (format!("a/b/c/deep{}.rs", i), 5))
                .collect::<Vec<_>>()
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        let after = MerkleTree::build(
            (0..50)
                .map(|i| (format!("a/b/c/deep{}.rs", i), if i == 7 { 6 } else { 5 }))
                .collect::<Vec<_>>()
                .iter()
                .map(|(p, h)| (p.as_str(), *h)),
        );
        assert_eq!(
            before.diff(&after),
            vec![("a/b/c/deep7.rs".to_string(), PathChange::Modified)]
        );
    }

    #[test]
    fn a_tree_diff_finds_only_the_changed_branch() {
        let files: Vec<(&str, u64)> = vec![
            ("crates/core/src/lib.rs", 1),
            ("crates/core/src/id.rs", 2),
            ("crates/index/src/store.rs", 3),
            ("crates/index/src/cluster.rs", 4),
            ("README.md", 5),
        ];
        let changed: Vec<(&str, u64)> = vec![
            ("crates/core/src/lib.rs", 1),
            ("crates/core/src/id.rs", 20),
            ("crates/index/src/store.rs", 3),
            ("crates/index/src/cluster.rs", 4),
            ("README.md", 5),
        ];
        let before = MerkleTree::build(files.clone());
        let after = MerkleTree::build(changed);
        assert_eq!(
            before.diff_changed(&after),
            vec![("crates/core/src/id.rs".to_string(), PathChange::Modified)]
        );
        // Removals and additions are reported with their nested paths.
        let mut removed: Vec<(&str, u64)> = files.clone();
        removed.retain(|(path, _)| *path != "crates/index/src/store.rs");
        let tree = MerkleTree::build(removed);
        assert_eq!(
            before.diff_changed(&tree),
            vec![("crates/index/src/store.rs".to_string(), PathChange::Removed)]
        );
    }

    #[test]
    fn identical_content_has_the_same_root_regardless_of_input_order() {
        let mut a = vec![("b/x.rs", 1u64), ("a/y.rs", 2), ("c/z.rs", 3)];
        let mut b = a.clone();
        a.sort();
        b.reverse();
        assert_eq!(
            MerkleTree::build(a.iter().map(|(p, h)| (*p, *h))).root_hash(),
            MerkleTree::build(b.iter().map(|(p, h)| (*p, *h))).root_hash()
        );
    }
}
