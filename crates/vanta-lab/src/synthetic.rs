//! A synthetic repository, generated rather than checked in.
//!
//! The benchmarks need a repository of a known shape, and a real one would make
//! every measurement depend on which repository someone happened to run it
//! against — so the shape is a parameter and the content is generated from a
//! seed. That is what makes two runs comparable and a regression detectable.

use vanta_core::{
    Channel, EntityId, Evidence, FileEntity, FileFingerprint, SymbolEntity, SymbolKind,
};

/// A generated repository.
pub struct Repo {
    pub files: Vec<FileEntity>,
    pub symbols: Vec<SymbolEntity>,
    /// `(caller, callee)` call pairs, in file order.
    pub calls: Vec<(EntityId, EntityId)>,
    /// File ids by index, for callers that want to address one directly.
    pub file_ids: Vec<EntityId>,
    pub symbol_ids: Vec<EntityId>,
}

impl Repo {
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn symbol_count(&self) -> usize {
        self.symbols.len()
    }

    pub fn edge_count(&self) -> usize {
        self.calls.len()
    }

    pub fn file(&self, index: usize) -> &FileEntity {
        &self.files[index]
    }

    pub fn file_id(&self, index: usize) -> EntityId {
        self.file_ids[index]
    }

    pub fn symbols_in(&self, file: EntityId) -> Vec<EntityId> {
        self.symbols
            .iter()
            .filter(|s| s.file == file)
            .map(|s| s.id)
            .collect()
    }
}

/// What shape of repository to generate.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub files: usize,
    /// Declarations per file.
    pub symbols_per_file: usize,
    /// Calls each symbol makes.
    pub calls_per_symbol: usize,
}

impl Default for Shape {
    fn default() -> Self {
        Shape {
            files: 200,
            symbols_per_file: 10,
            calls_per_symbol: 3,
        }
    }
}

impl Shape {
    pub fn small() -> Self {
        Shape {
            files: 20,
            symbols_per_file: 5,
            calls_per_symbol: 2,
        }
    }

    pub fn medium() -> Self {
        Shape::default()
    }

    pub fn large() -> Self {
        Shape {
            files: 2_000,
            symbols_per_file: 10,
            calls_per_symbol: 4,
        }
    }

    pub fn total_symbols(&self) -> usize {
        self.files * self.symbol_per_file()
    }

    fn symbol_per_file(&self) -> usize {
        self.symbols_per_file
    }

    /// Total edges the shape implies.
    pub fn total_edges(&self) -> usize {
        self.files * self.symbols_per_file * self.calls_per_symbol
    }
}

/// Generate a repository of a given shape.
///
/// Ids are `1`-based, because `EntityId::PRIMARY` is `0` and a generated id
/// should never collide with the sentinel the index uses for "unknown".
pub fn generate(shape: Shape) -> Repo {
    let mut files = Vec::with_capacity(shape.files);
    let mut symbols = Vec::with_capacity(shape.total_symbols());
    let mut calls = Vec::with_capacity(shape.total_edges());
    let mut file_ids = Vec::with_capacity(shape.files);
    let mut symbol_ids = Vec::with_capacity(shape.total_symbols());

    // Ids are allocated in one pass so a symbol's id is a pure function of its
    // position, which is what makes a benchmark reproducible.
    let mut next_file: u32 = 1;
    let mut next_symbol: u32 = 1;
    // `shape.files * symbols_per_file` symbols laid out contiguously, so a call
    // target is an index computation rather than a search.
    let symbols_per_file = shape.symbols_per_file;
    let total_files = shape.files;
    let symbols_per_repo = total_files * symbols_per_file;

    for f in 0..total_files {
        let file_id = EntityId::new(0, next_file);
        next_file += 1;
        file_ids.push(file_id);
        let path = format!("src/pkg{}/mod{}.rs", f / 20, f);
        let mut file = FileEntity::new(file_id, path, "rust");
        file.size = 1_000 + (f as u64) * 37;
        file.modified_ms = 1_000 + f as u64;
        file.fingerprint = FileFingerprint::new(f as u64 + 1, f as u64 + 1);
        files.push(file);

        for s in 0..symbols_per_file {
            let symbol_id = EntityId::new(0, next_symbol);
            next_symbol += 1;
            symbol_ids.push(symbol_id);
            let qualified = format!("pkg{}.sym{}", f, s);
            let mut symbol = SymbolEntity::new(
                symbol_id,
                file_id,
                &qualified,
                if s == 0 {
                    SymbolKind::Struct
                } else {
                    SymbolKind::Function
                },
                1 + (s as u32) * 20,
                1 + (s as u32) * 20 + 18,
            );
            symbol.qualified_name = qualified.clone();
            // A non-zero fingerprint at every level, so a change to one is
            // detectable rather than reading as "uncomputed".
            let base = symbol_id.raw();
            symbol.fingerprint =
                vanta_core::SymbolFingerprint::new(base, base + 1, base + 2, base + 3, base + 4);
            symbols.push(symbol);

            // Calls reach forward, so a change propagates toward later files and
            // the frontier is a real set rather than the whole repository.
            for c in 0..shape.calls_per_symbol {
                let target_index = (f * symbols_per_file + s + c + 1) % symbols_per_repo;
                let target = EntityId::new(0, target_index as u32 + 1);
                // No self-calls: the influence matrix refuses them, and generating
                // them would make the edge count disagree with the matrix's.
                if target != symbol_id {
                    calls.push((symbol_id, target));
                }
            }
        }
    }

    Repo {
        files,
        symbols,
        calls,
        file_ids,
        symbol_ids,
    }
}

/// The evidence a generated call carries.
///
/// Resolved, because a generated repository models a statically-typed codebase.
/// A benchmark on `NameMatch` evidence would measure the confidence filter, not
/// the incremental machinery.
pub fn call_evidence(target: EntityId) -> Evidence {
    Evidence::ResolvedSymbol { symbol: target }
}

/// The channel a generated call travels on.
pub const CALL_CHANNEL: Channel = Channel::Callees;

/// A fingerprint for a generated symbol with one level moved.
///
/// The benchmark needs a *plausible* edit, not an arbitrary one, because the
/// whole measurement is "how many symbols does this edit reach".
pub fn edited(symbol: &SymbolEntity, level: vanta_core::Level) -> SymbolEntity {
    let mut edited = symbol.clone();
    match level {
        vanta_core::Level::Equal => {}
        vanta_core::Level::Body | vanta_core::Level::Behavior => {
            edited.fingerprint.behavior ^= 0xFF;
        }
        vanta_core::Level::Dependency => {
            edited.fingerprint.dependency ^= 0xFF;
        }
        vanta_core::Level::Interface => {
            edited.fingerprint.interface ^= 0xFF;
        }
        vanta_core::Level::Structure => {
            edited.fingerprint.structure ^= 0xFF;
        }
        vanta_core::Level::Identity => {
            edited.fingerprint.identity ^= 0xFF;
        }
    }
    edited
}

/// A file's fingerprint with the content moved but the AST held.
///
/// The reformat case — the most common save in an editor, and the one the whole
/// design exists for.
pub fn reformatted(file: &FileEntity) -> FileEntity {
    let mut reformatted = file.clone();
    reformatted.fingerprint =
        FileFingerprint::new(file.fingerprint.content ^ 0xFF, file.fingerprint.ast);
    reformatted
}

/// Names of the generated symbols, for a human-readable benchmark report.
pub fn symbol_names(repo: &Repo, limit: usize) -> Vec<String> {
    repo.symbols
        .iter()
        .take(limit)
        .map(|s| s.qualified_name.clone())
        .collect()
}
