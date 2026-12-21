//! Name and path resolution.
//!
//! This is the only index where a wrong answer is a wrong answer rather than a
//! missed optimisation. The influence matrices can be rebuilt; a resolution
//! cannot. So this one is built to fail closed: a name with no entry is reported
//! as unresolved, never guessed at.

use std::collections::HashMap;

use vanta_core::{EntityId, ShardId, ShardRouter, SymbolKind, VantaError};

/// A declaration found by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameHit {
    pub symbol: EntityId,
    pub file: EntityId,
    pub kind: SymbolKind,
}

/// Symbols whose name matches exactly, in id order.
///
/// The order is by id, not by insertion, so two runs over the same content give
/// the same list — an agent's context must not reorder itself between saves.
#[derive(Debug, Default, Clone)]
pub struct DirectIndex {
    /// file path ? file id.
    paths: HashMap<String, EntityId>,
    /// file id ? path, for the reverse lookup a rename needs.
    paths_by_id: HashMap<u64, String>,
    /// fully qualified name ? every symbol carrying it.
    qualified: HashMap<String, Vec<EntityId>>,
    /// bare name ? every symbol carrying it, for a caller that does not know the
    /// container.
    bare: HashMap<String, Vec<EntityId>>,
    /// symbol id ? the row needed to render a hit.
    rows: HashMap<u64, NameHit>,
    /// symbol id ? the qualified name it was registered under, so a removal by
    /// id can find that name in constant time. `qualified` is keyed by name and
    /// `rows` by id, so neither alone can answer "what was this id called".
    names: HashMap<u64, String>,
}

impl DirectIndex {
    pub fn new() -> Self {
        DirectIndex::default()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.paths.is_empty()
    }

    pub fn file_count(&self) -> usize {
        self.paths.len()
    }

    pub fn symbol_count(&self) -> usize {
        self.rows.len()
    }

    pub fn path_count(&self) -> usize {
        self.paths.len()
    }

    /// Register a file. A re-registration at the same path replaces the id, which
    /// is what a rename looks like from here.
    pub fn put_file(&mut self, path: &str, id: EntityId) -> Result<(), VantaError> {
        if let Some(previous) = self.paths.insert(path.to_string(), id) {
            self.paths_by_id.remove(&previous.raw());
        }
        self.paths_by_id.insert(id.raw(), path.to_string());
        Ok(())
    }

    pub fn id_of_path(&self, path: &str) -> Option<EntityId> {
        self.paths.get(path).copied()
    }

    pub fn path_of_id(&self, id: EntityId) -> Option<&str> {
        self.paths_by_id.get(&id.raw()).map(|s| s.as_str())
    }

    /// Re-point a path at a new id, moving its keys. Used by a rename, where the
    /// id stays but the path changes.
    pub fn rename_path(&mut self, from: &str, to: &str, id: EntityId) -> Result<(), VantaError> {
        if self.paths.remove(from).is_none() {
            return Err(VantaError::internal(format!(
                "cannot rename unknown path {from}"
            )));
        }
        self.paths_by_id.remove(&id.raw());
        self.put_file(to, id)
    }

    /// Forget a path. Symbols are left in place: a stored reference may still
    /// name them, and the index is not the authority on whether they exist.
    pub fn forget_file(&mut self, path: &str) {
        if let Some(id) = self.paths.remove(path) {
            self.paths_by_id.remove(&id.raw());
        }
    }

    /// Register a symbol under its qualified and bare names.
    pub fn put_symbol(&mut self, qualified_name: &str, hit: NameHit) -> Result<(), VantaError> {
        if let Some(existing) = self.rows.get(&hit.symbol.raw()) {
            if existing.file != hit.file {
                return Err(VantaError::internal(format!(
                    "symbol {} is already attributed to another file",
                    hit.symbol
                )));
            }
        }
        self.qualified
            .entry(qualified_name.to_string())
            .or_default()
            .push(hit.symbol);
        if let Some((_, bare)) = qualified_name.rsplit_once('.') {
            self.bare
                .entry(bare.to_string())
                .or_default()
                .push(hit.symbol);
        }
        self.rows.insert(hit.symbol.raw(), hit);
        self.names
            .insert(hit.symbol.raw(), qualified_name.to_string());
        Ok(())
    }

    /// Remove a symbol's name entries. A removal is not an error when the symbol
    /// is already gone: a delete can arrive twice.
    pub fn forget_symbol(&mut self, qualified_name: &str, symbol: EntityId) {
        if let Some(entry) = self.qualified.get_mut(qualified_name) {
            entry.retain(|s| *s != symbol);
            if entry.is_empty() {
                self.qualified.remove(qualified_name);
            }
        }
        if let Some((_, bare)) = qualified_name.rsplit_once('.') {
            if let Some(entry) = self.bare.get_mut(bare) {
                entry.retain(|s| *s != symbol);
                if entry.is_empty() {
                    self.bare.remove(bare);
                }
            }
        }
        self.rows.remove(&symbol.raw());
        self.names.remove(&symbol.raw());
    }

    /// Remove a symbol by id alone.
    ///
    /// The counterpart to [`DirectIndex::forget_symbol`] for a caller that has
    /// an id and not the name - a file being deleted knows its symbols by id and
    /// would otherwise have to be read back out of the store to learn their
    /// qualified names. Leaving the name entries behind is not an option: a
    /// deleted file that still resolves its old names is a deleted file that
    /// still answers questions.
    pub fn forget_symbol_id(&mut self, symbol: EntityId) {
        // The name is read out of `names` rather than by scanning `qualified`:
        // a file with n symbols would otherwise cost n scans of the whole name
        // map, so deleting one large file is quadratic.
        if let Some(name) = self.names.remove(&symbol.raw()) {
            self.forget_symbol(&name, symbol);
        } else {
            self.rows.remove(&symbol.raw());
        }
    }

    /// Exact fully qualified match.
    pub fn resolve(&self, qualified_name: &str) -> Vec<NameHit> {
        self.qualified
            .get(qualified_name)
            .map(|ids| self.hits(ids))
            .unwrap_or_default()
    }

    /// Exact bare-name match, across containers.
    pub fn resolve_bare(&self, name: &str) -> Vec<NameHit> {
        self.bare
            .get(name)
            .map(|ids| self.hits(ids))
            .unwrap_or_default()
    }

    /// Candidates for a possibly-unqualified name.
    ///
    /// Qualified first, then bare: a name that is both is unambiguous only in one
    /// container, and preferring the qualified hit avoids reporting a same-named
    /// method from an unrelated type as an equally good answer.
    pub fn candidates(&self, name: &str) -> Vec<NameHit> {
        let mut out = self.resolve(name);
        if out.is_empty() {
            out = self.resolve_bare(name);
        }
        out
    }

    pub fn hit(&self, symbol: EntityId) -> Option<NameHit> {
        self.rows.get(&symbol.raw()).copied()
    }

    pub fn has(&self, symbol: EntityId) -> bool {
        self.rows.contains_key(&symbol.raw())
    }

    /// Symbols in a file, by id order.
    pub fn symbols_in_file(&self, file: EntityId) -> Vec<EntityId> {
        let mut ids: Vec<EntityId> = self
            .rows
            .values()
            .filter(|hit| hit.file == file)
            .map(|hit| EntityId::from_raw(hit.symbol.raw()))
            .collect();
        ids.sort();
        ids
    }

    /// Iterate the name map without building a `Vec`.
    ///
    /// `files` is the ordered form and is what a caller usually wants; this is for
    /// the per-file walk, where allocating a list of every path to iterate it once
    /// is the dominant cost on a large repository.
    pub fn files_iter(&self) -> impl Iterator<Item = (&str, EntityId)> + '_ {
        self.paths.iter().map(|(p, i)| (p.as_str(), *i))
    }

    /// All files, in path order.
    pub fn files(&self) -> Vec<(String, EntityId)> {
        let mut out: Vec<(String, EntityId)> =
            self.paths.iter().map(|(p, i)| (p.clone(), *i)).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn approx_bytes(&self) -> u64 {
        // Keys dominate. A short name is a 32-byte string plus a 24-byte key; the
        // estimate is a count times a constant rather than a measurement, because
        // the budget must be cheap to consult.
        let paths = self.paths.len() as u64;
        let names = (self.qualified.len() + self.bare.len()) as u64;
        let rows = self.rows.len() as u64;
        paths * 64 + names * 96 + rows * 32
    }

    /// Which shard a path belongs to, under a router.
    ///
    /// Read through the router rather than assuming shard 0, so a partitioned
    /// build does not need to touch the call sites.
    pub fn shard_of(path: &str, router: &dyn ShardRouter) -> ShardId {
        router.route_file(path)
    }

    /// Drop everything. The store rebuilds from authoritative rows.
    pub fn clear(&mut self) {
        self.paths.clear();
        self.paths_by_id.clear();
        self.qualified.clear();
        self.bare.clear();
        self.rows.clear();
        self.names.clear();
    }

    fn hits(&self, ids: &[EntityId]) -> Vec<NameHit> {
        let mut out: Vec<NameHit> = ids
            .iter()
            .filter_map(|i| self.rows.get(&i.raw()).copied())
            .collect();
        // `resolve` must not depend on insertion order: an agent's context is
        // cached against a fingerprint, and a reordering would read as a change.
        out.sort_by_key(|h| h.symbol);
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(symbol: u32, file: u32, kind: SymbolKind) -> NameHit {
        NameHit {
            symbol: EntityId::new(0, symbol),
            file: EntityId::new(0, file),
            kind,
        }
    }

    fn index_with_a_method() -> DirectIndex {
        let mut index = DirectIndex::new();
        index
            .put_file("src/server.rs", EntityId::new(0, 1))
            .expect("file");
        index
            .put_symbol("Server.serve", hit(10, 1, SymbolKind::Method))
            .expect("symbol");
        index
    }

    #[test]
    fn a_qualified_name_resolves() {
        let index = index_with_a_method();
        let found = index.resolve("Server.serve");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].symbol, EntityId::new(0, 10));
        assert_eq!(found[0].kind, SymbolKind::Method);
    }

    #[test]
    fn an_unknown_name_resolves_to_nothing_rather_than_a_guess() {
        // The property that separates this index from the influence matrices: a
        // wrong hit here is a wrong answer, not a missed optimisation.
        let index = index_with_a_method();
        assert!(index.resolve("Server.handle").is_empty());
        assert!(index.resolve("").is_empty());
        assert!(index.resolve_bare("nope").is_empty());
    }

    #[test]
    fn a_bare_name_finds_every_container() {
        let mut index = index_with_a_method();
        index
            .put_symbol("Client.serve", hit(11, 2, SymbolKind::Method))
            .expect("symbol");
        let found = index.resolve_bare("serve");
        assert_eq!(found.len(), 2, "two methods share the name");
    }

    #[test]
    fn a_qualified_query_prefers_the_qualified_hit() {
        let mut index = index_with_a_method();
        index
            .put_symbol("Client.serve", hit(11, 2, SymbolKind::Method))
            .expect("symbol");
        let found = index.candidates("Server.serve");
        assert_eq!(found.len(), 1, "the bare-name match is not a candidate");
        assert_eq!(found[0].symbol, EntityId::new(0, 10));
    }

    #[test]
    fn an_unqualified_query_falls_back_to_the_bare_index() {
        let index = index_with_a_method();
        let found = index.candidates("serve");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].symbol, EntityId::new(0, 10));
    }

    #[test]
    fn resolution_order_does_not_depend_on_insertion_order() {
        // An agent's context is cached against a fingerprint; a reordered list
        // would read as a change and invalidate for no reason.
        let mut forward = DirectIndex::new();
        for i in 0..5 {
            forward
                .put_symbol(&format!("T.m{}", 4 - i), hit(4 - i, 1, SymbolKind::Method))
                .expect("symbol");
        }
        let mut reversed = DirectIndex::new();
        for i in 0..5 {
            reversed
                .put_symbol(&format!("T.m{}", i), hit(i, 1, SymbolKind::Method))
                .expect("symbol");
        }
        let a = forward.resolve("T.m0");
        let b = reversed.resolve("T.m0");
        assert_eq!(a, b);
    }

    #[test]
    fn a_top_level_name_has_no_bare_entry_beyond_itself() {
        // `main` has no container, so registering it must not create an empty
        // bare key that could later match something.
        let mut index = DirectIndex::new();
        index
            .put_file("src/main.rs", EntityId::new(0, 1))
            .expect("file");
        index
            .put_symbol("main", hit(1, 1, SymbolKind::Function))
            .expect("symbol");
        assert_eq!(index.resolve("main").len(), 1);
        assert!(index.resolve_bare("main").is_empty());
    }

    #[test]
    fn a_path_resolves_both_ways() {
        let index = index_with_a_method();
        assert_eq!(index.id_of_path("src/server.rs"), Some(EntityId::new(0, 1)));
        assert_eq!(index.path_of_id(EntityId::new(0, 1)), Some("src/server.rs"));
        assert_eq!(index.id_of_path("src/missing.rs"), None);
    }

    #[test]
    fn re_registering_a_path_replaces_the_id() {
        let mut index = DirectIndex::new();
        index
            .put_file("src/a.rs", EntityId::new(0, 1))
            .expect("file");
        index
            .put_file("src/a.rs", EntityId::new(0, 2))
            .expect("file");
        assert_eq!(index.id_of_path("src/a.rs"), Some(EntityId::new(0, 2)));
        assert_eq!(
            index.path_of_id(EntityId::new(0, 1)),
            None,
            "the old id is not dangling"
        );
        assert_eq!(index.path_count(), 1);
    }

    #[test]
    fn a_rename_moves_the_path_and_keeps_the_id() {
        let mut index = index_with_a_method();
        index
            .rename_path("src/server.rs", "src/http/server.rs", EntityId::new(0, 1))
            .expect("rename");
        assert_eq!(
            index.id_of_path("src/http/server.rs"),
            Some(EntityId::new(0, 1))
        );
        assert_eq!(index.id_of_path("src/server.rs"), None);
        assert_eq!(
            index.path_of_id(EntityId::new(0, 1)),
            Some("src/http/server.rs")
        );
    }

    #[test]
    fn renaming_an_unknown_path_is_an_error() {
        let mut index = DirectIndex::new();
        assert!(index
            .rename_path("src/nope.rs", "src/nope2.rs", EntityId::new(0, 1))
            .is_err());
    }

    #[test]
    fn a_symbol_may_not_be_attributed_to_two_files() {
        // Two files claiming one id means a rename was applied to the name index
        // but not to the attribution, and every hit would resolve ambiguously.
        let mut index = DirectIndex::new();
        index
            .put_symbol("f", hit(1, 10, SymbolKind::Function))
            .expect("symbol");
        assert!(index
            .put_symbol("f", hit(1, 11, SymbolKind::Function))
            .is_err());
    }

    #[test]
    fn a_symbol_may_not_be_attributed_twice_to_the_same_file() {
        let mut index = DirectIndex::new();
        index
            .put_symbol("f", hit(1, 10, SymbolKind::Function))
            .expect("symbol");
        assert!(index
            .put_symbol("f", hit(1, 10, SymbolKind::Function))
            .is_ok());
    }

    #[test]
    fn forgetting_a_symbol_clears_both_names() {
        let mut index = index_with_a_method();
        index.forget_symbol("Server.serve", EntityId::new(0, 10));
        assert!(index.resolve("Server.serve").is_empty());
        assert!(
            index.resolve_bare("serve").is_empty(),
            "no stale bare entry"
        );
        assert!(!index.has(EntityId::new(0, 10)));
    }

    #[test]
    fn forgetting_a_symbol_twice_is_not_an_error() {
        let mut index = index_with_a_method();
        index.forget_symbol("Server.serve", EntityId::new(0, 10));
        index.forget_symbol("Server.serve", EntityId::new(0, 10));
        assert_eq!(index.symbol_count(), 0);
    }

    #[test]
    fn forgetting_one_of_several_same_named_symbols_keeps_the_others() {
        let mut index = index_with_a_method();
        index
            .put_symbol("Client.serve", hit(11, 2, SymbolKind::Method))
            .expect("symbol");
        index.forget_symbol("Client.serve", EntityId::new(0, 11));
        let left = index.resolve_bare("serve");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].symbol, EntityId::new(0, 10));
    }

    #[test]
    fn symbols_in_a_file_are_listed_in_id_order() {
        let mut index = DirectIndex::new();
        index
            .put_file("src/a.rs", EntityId::new(0, 1))
            .expect("file");
        for n in [30, 10, 20] {
            index
                .put_symbol(&format!("f{}", n), hit(n, 1, SymbolKind::Function))
                .expect("symbol");
        }
        assert_eq!(
            index.symbols_in_file(EntityId::new(0, 1)),
            vec![
                EntityId::new(0, 10),
                EntityId::new(0, 20),
                EntityId::new(0, 30)
            ]
        );
        assert!(index.symbols_in_file(EntityId::new(0, 2)).is_empty());
    }

    #[test]
    fn files_are_listed_in_path_order() {
        let mut index = DirectIndex::new();
        for (path, n) in [("src/c.rs", 3), ("src/a.rs", 1), ("src/b.rs", 2)] {
            index.put_file(path, EntityId::new(0, n)).expect("file");
        }
        let paths: Vec<String> = index.files().into_iter().map(|(p, _)| p).collect();
        assert_eq!(paths, vec!["src/a.rs", "src/b.rs", "src/c.rs"]);
    }

    #[test]
    fn resident_cost_grows_with_the_data() {
        let mut index = DirectIndex::new();
        let empty = index.approx_bytes();
        index
            .put_file("src/a.rs", EntityId::new(0, 1))
            .expect("file");
        let with_file = index.approx_bytes();
        assert!(with_file > empty);
        index
            .put_symbol("a", hit(1, 1, SymbolKind::Function))
            .expect("symbol");
        assert!(index.approx_bytes() > with_file);
    }

    #[test]
    fn a_multi_shard_id_is_accepted_but_does_not_alias_shard_zero() {
        // The seam: ids from another shard are storable now, so a partitioned
        // build is additive.
        let mut index = DirectIndex::new();
        index
            .put_file("src/a.rs", EntityId::new(1, 5))
            .expect("file");
        assert_eq!(index.id_of_path("src/a.rs"), Some(EntityId::new(1, 5)));
        assert_ne!(index.id_of_path("src/a.rs"), Some(EntityId::new(0, 5)));
    }

    #[test]
    fn the_shard_of_a_path_comes_from_the_router() {
        struct Split;
        impl ShardRouter for Split {
            fn route_file(&self, path: &str) -> ShardId {
                if path.starts_with("backend/") {
                    1
                } else {
                    0
                }
            }
            fn shard_count(&self) -> ShardId {
                2
            }
        }
        assert_eq!(DirectIndex::shard_of("backend/src/a.rs", &Split), 1);
        assert_eq!(DirectIndex::shard_of("frontend/src/a.ts", &Split), 0);
    }

    #[test]
    fn clearing_wipes_everything() {
        let mut index = index_with_a_method();
        index.clear();
        assert!(index.is_empty());
        assert_eq!(index.file_count(), 0);
        assert_eq!(index.symbol_count(), 0);
        assert_eq!(index.approx_bytes(), 0);
        assert!(index.resolve("Server.serve").is_empty());
    }

    #[test]
    fn a_duplicate_registration_does_not_produce_duplicate_hits() {
        let mut index = DirectIndex::new();
        index
            .put_symbol("f", hit(1, 1, SymbolKind::Function))
            .expect("symbol");
        index
            .put_symbol("f", hit(1, 1, SymbolKind::Function))
            .expect("symbol");
        assert_eq!(index.resolve("f").len(), 1);
    }
}
