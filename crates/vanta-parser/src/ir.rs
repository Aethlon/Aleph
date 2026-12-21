//! The Semantic IR: the boundary between tree-sitter and everything else.
//!
//! Nothing downstream of this crate sees a `tree_sitter::Node`. Six grammars
//! with six node-kind vocabularies, six ways of spelling a method receiver and
//! six ways of losing track of a comment all leak straight through a raw tree,
//! and every one of those leaks becomes a fingerprint difference the delta
//! engine then reports as a change. So the extractors in [`crate::rules`] emit
//! these structures instead, and nothing else.
//!
//! Three properties the IR exists to guarantee:
//!
//! 1. **Kind normalisation.** A Go method and a Rust method are both
//!    [`SymbolKind::Method`]. Without that, a query for "all methods" returns
//!    one language's methods and silently misses the rest.
//! 2. **Provenance.** Every [`IrReference`] carries an [`Evidence`], because a
//!    resolved import and a dynamic dispatch deserve different confidence and
//!    flattening them to one number makes either the graph wrong or useless.
//! 3. **Fingerprints computed from text, not from tree-sitter.** Each symbol
//!    carries the three regions - interface, structure, behaviour - as
//!    normalised strings, and [`IrSymbol::fingerprint`] hashes them. The
//!    per-level contract is written out on that method, and it is the contract
//!    the whole engine rests on.
//!
//! What the IR deliberately does *not* carry: `EntityId`s, file handles,
//! or anything about the store. A unit is a pure function of the bytes it was
//! produced from, which is what makes re-parsing identical content produce a
//! byte-identical fingerprint.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use vanta_core::{EntityId, FileFingerprint, SymbolFingerprint, SymbolKind};
// Re-exported so the per-language rules can name the provenance type without
// every one of them re-deriving the `vanta_core` path. The authority for
// confidence scoring stays in vanta-core; this is an alias, not a copy.
pub use vanta_core::Evidence;

use crate::parse::PendingParse;

/// Domain separators for the primitive hashes.
///
/// `SymbolFingerprint::hash_bytes` treats a zero seed as "use the FNV offset
/// basis", so a non-zero seed is also a way of saying *which level is this*: the
/// same text at two levels must not collide, and two colliding levels would
/// make `classify_symbol` report a level that did not move.
const SEED_IDENTITY: u64 = 0x4944_454e_5449_5459;
const SEED_STRUCTURE: u64 = 0x5354_5255_4354_5552;
const SEED_INTERFACE: u64 = 0x494e_5445_5246_4143;
const SEED_DEPENDENCY: u64 = 0x4445_5045_4e44_4559;
const SEED_BEHAVIOR: u64 = 0x4245_4841_5649_4f52;

/// How a name is used.
///
/// Ordinals are not persisted, but new variants are appended rather than
/// inserted: a variant added in the middle would silently re-classify every
/// reference already in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ReferenceKind {
    /// The name is the callee of a call.
    Call,
    /// The name appears in a type position: a parameter type, a return type, a
    /// generic argument, a cast.
    TypeUse,
    /// The name is read as a value.
    ValueRead,
    /// The declaration names a supertype: a base class, an implemented
    /// interface, a trait bound.
    Inherit,
    /// The declaration is annotated by this name.
    Decorator,
}

impl ReferenceKind {
    /// The persisted spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            ReferenceKind::Call => "call",
            ReferenceKind::TypeUse => "type_use",
            ReferenceKind::ValueRead => "value_read",
            ReferenceKind::Inherit => "inherit",
            ReferenceKind::Decorator => "decorator",
        }
    }
}

/// One declaration, as six grammars agree to describe it.
///
/// The five fingerprint inputs are `name` + `kind` + `container` (which
/// [`fingerprint`](IrSymbol::fingerprint) combines into `identity`), `interface`,
/// `structure`, `dependencies` and `behavior`. They are stored as text rather
/// than as pre-computed hashes so a fingerprint can be recomputed, compared and
/// explained long after the tree is gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrSymbol {
    /// The declared name.
    pub name: String,
    /// `container` joined to `name` with `.`. The resolution key.
    pub qualified_name: String,
    /// Normalised across languages.
    pub kind: SymbolKind,
    /// The enclosing declarations, e.g. `"Server"` or `"Server.handle"`.
    /// `None` at file scope.
    ///
    /// A *path* rather than a bare parent name so a reader can see the nesting
    /// without reconstructing it, and so two declarations that share a name at
    /// different depths stay distinguishable.
    pub container: Option<String>,
    /// 1-based, inclusive.
    pub start_line: u32,
    /// 1-based, inclusive.
    pub end_line: u32,
    /// The signature: everything up to the body, whitespace-collapsed.
    ///
    /// The `interface` input. Empty is never legitimate for a declaration the
    /// extractor recognised.
    pub interface: String,
    /// The declaration shape: node kinds and field names, no identifier text,
    /// no bodies.
    ///
    /// The `structure` input. See [`fingerprint`](IrSymbol::fingerprint) for
    /// why bodies are pruned here.
    pub structure: String,
    /// The names this declaration binds at its boundary, deduplicated.
    ///
    /// The `dependency` input. Order is not significant.
    pub dependencies: Vec<String>,
    /// The body: control flow and effects, no formatting, no comments.
    ///
    /// The `behavior` input. Empty means *absent*, not *unchanged*: a
    /// declaration with no body genuinely has no behaviour fingerprint, and
    /// `classify_symbol` widens rather than narrows when one side is missing.
    pub behavior: String,
}

impl IrSymbol {
    /// A declaration with nothing but its identity filled in.
    ///
    /// The extractors build on this and set the fingerprint inputs
    /// themselves, because the three regions come from three different parts of
    /// the node.
    pub fn new(
        name: impl Into<String>,
        kind: SymbolKind,
        start_line: u32,
        end_line: u32,
    ) -> IrSymbol {
        let name = name.into();
        IrSymbol {
            qualified_name: name.clone(),
            name,
            kind,
            container: None,
            start_line,
            end_line,
            interface: String::new(),
            structure: String::new(),
            dependencies: Vec::new(),
            behavior: String::new(),
        }
    }

    /// Compute the five-level fingerprint.
    ///
    /// The per-level contract, which is the whole premise of the engine:
    ///
    /// * **`identity`** - name, kind and container. The three things that decide
    ///   whether two declarations are the *same symbol* for resolution. A
    ///   rename or a move is the broadest possible change and everything below
    ///   is moot.
    /// * **`structure`** - the declaration's shape with every body pruned at
    ///   every depth, and no identifier text. Distinguishes a struct from a
    ///   union with the same name and arity, and catches a field being added or
    ///   a parameter changing count, *without* catching a parameter being
    ///   renamed: a rename is a signature change, not a shape change, and
    ///   reporting `Structure` for it would wake the type's whole user set
    ///   instead of its callers. A type annotation is part of the shape here -
    ///   in these six languages the type *is* how a parameter is declared - so
    ///   `&[u32]` becoming `&mut [u32]` reports `StructuralChange` rather than
    ///   `InterfaceChange`. Both wake callers and type users, so this errs
    ///   towards over-reaching, which is the direction
    ///   [`vanta_core::ChangeClass`] is documented to prefer.
    /// * **`interface`** - the signature text with the body stripped and
    ///   whitespace runs collapsed. Invariant to reindentation and to a body
    ///   edit; a parameter, return type, visibility modifier or generic moving
    ///   all move it. Whitespace runs collapse to a single space rather than
    ///   being deleted, so token boundaries survive - which means a formatter
    ///   that adds a trailing comma to a parameter list produces a genuinely
    ///   different token stream and does move it. A pure reformat is caught one
    ///   level up, by `FileFingerprint::ast`.
    /// * **`dependency`** - the sorted, deduplicated set of names the symbol
    ///   binds at its *boundary*: the supertypes it inherits, the decorators
    ///   applied to it, the types named in its signature. Deliberately **not**
    ///   the names it mentions in its body - those belong to `behavior`. A body
    ///   that swaps one callee for another changes what the symbol does, not
    ///   what anything outside it can bind to, and folding those in would turn
    ///   every internal refactor into a dependency change that wakes the
    ///   symbol's importers for no reason.
    /// * **`behavior`** - the body as control flow and effects. Zero when the
    ///   declaration has no body, which `classify_symbol` treats as a widened
    ///   blast radius rather than as "unchanged".
    ///
    /// The dependency fold is order-independent by construction:
    /// `hash_combine` is an XOR-fold. That also makes it blind to duplicates -
    /// two identical items cancel - which is why `dependencies` is a
    /// deduplicated set. [`sort_dependencies`] canonicalises the stored order;
    /// it is not required for the hash to be correct.
    pub fn fingerprint(&self) -> SymbolFingerprint {
        let mut identity = SymbolFingerprint::hash_bytes(SEED_IDENTITY, self.name.as_bytes());
        identity = SymbolFingerprint::hash_bytes(identity, self.kind.as_str().as_bytes());
        identity = SymbolFingerprint::hash_bytes(
            identity,
            self.container.as_deref().unwrap_or("").as_bytes(),
        );

        let structure = SymbolFingerprint::hash_bytes(SEED_STRUCTURE, self.structure.as_bytes());
        let interface = SymbolFingerprint::hash_bytes(SEED_INTERFACE, self.interface.as_bytes());
        let dependency = self.dependency_hash();

        // Left at zero when absent: `SymbolFingerprint::has_behavior` reads zero
        // as "not computed", and treating a missing measurement as "unchanged"
        // is the direction that silently narrows a blast radius.
        let behavior = if self.behavior.is_empty() {
            0
        } else {
            SymbolFingerprint::hash_bytes(SEED_BEHAVIOR, self.behavior.as_bytes())
        };

        SymbolFingerprint::new(identity, structure, interface, dependency, behavior)
    }

    /// The order-independent set fold over `dependencies`.
    fn dependency_hash(&self) -> u64 {
        let mut set = SymbolFingerprint::hash_bytes(SEED_DEPENDENCY, b"vanta.dependency");
        for name in &self.dependencies {
            let item = SymbolFingerprint::hash_bytes(SEED_DEPENDENCY, name.as_bytes());
            set = SymbolFingerprint::hash_combine(set, item);
        }
        set
    }

    /// Sort and deduplicate `dependencies`.
    ///
    /// The hash does not need it; the *stored* form does, so that two units
    /// differing only in import order are equal as data and not merely equal as
    /// hashes.
    pub fn sort_dependencies(&mut self) {
        self.dependencies.sort();
        self.dependencies.dedup();
    }

    /// How many declarations enclose this one.
    pub fn depth(&self) -> usize {
        match &self.container {
            None => 0,
            Some(path) if path.is_empty() => 0,
            Some(path) => path.split('.').count(),
        }
    }

    /// Whether this is a method rather than a free function.
    pub fn is_method(&self) -> bool {
        self.kind == SymbolKind::Method
    }

    /// Whether a behaviour fingerprint was actually computed.
    pub fn has_behavior(&self) -> bool {
        !self.behavior.is_empty()
    }

    /// Whether this declaration's span covers `line`.
    ///
    /// Inclusive at both ends, matching [`vanta_core::SymbolEntity::spans_line`]:
    /// two adjacent declarations sharing a boundary line would otherwise both
    /// claim every reference on it.
    pub fn spans_line(&self, line: u32) -> bool {
        line >= self.start_line && line <= self.end_line
    }
}

/// One module the file pulls from, and the name it binds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct IrImport {
    /// The module path as written: `std::collections`, `../utils`, `@app/x`,
    /// `<vector>`.
    ///
    /// Kept whole rather than reduced to a basename. Resolving a relative
    /// specifier needs the path, and reducing it to a basename conflates every
    /// `index` and `utils` module in the tree.
    pub module: String,
    /// The name bound from that module.
    ///
    /// The basename of a wildcard or side-effect import, and the local alias
    /// where there is one.
    pub name: String,
    /// 1-based line of the import declaration, for span attribution.
    pub line: u32,
    /// The original name when the binding is an alias (`import x as y`).
    #[serde(default)]
    pub original: Option<String>,
}

impl IrImport {
    pub fn new(module: impl Into<String>, name: impl Into<String>, line: u32) -> IrImport {
        IrImport {
            module: module.into(),
            name: name.into(),
            line,
            original: None,
        }
    }

    /// Record the pre-alias name so the resolver can follow it.
    pub fn with_original(mut self, original: impl Into<String>) -> IrImport {
        self.original = Some(original.into());
        self
    }
}

/// One named use of another declaration, with what the extractor could prove
/// about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrReference {
    /// The referenced name, resolved as far as a parser can: the last segment
    /// of a qualified path, so `std::io::Error` is recorded as `Error`.
    pub name: String,
    /// 1-based line of the reference.
    pub line: u32,
    /// How the name is used.
    pub kind: ReferenceKind,
    /// What the extractor actually saw.
    ///
    /// Travels with the edge rather than being looked up later, because
    /// confidence gates impact propagation: a `DynamicDispatch` site is
    /// recorded and shown as a caveat, not used to wake dependents.
    pub evidence: Evidence,
    /// The textual receiver of a member call (`helper` in `helper.run()`), when
    /// the grammar exposes one. `None` for bare calls and for languages whose
    /// extractor does not record it yet.
    #[serde(default)]
    pub receiver: Option<String>,
}

impl IrReference {
    pub fn new(
        name: impl Into<String>,
        line: u32,
        kind: ReferenceKind,
        evidence: Evidence,
    ) -> IrReference {
        IrReference {
            name: name.into(),
            line,
            kind,
            evidence,
            receiver: None,
        }
    }

    /// Attach the receiver text a member call was written with.
    pub fn with_receiver(mut self, receiver: impl Into<String>) -> IrReference {
        self.receiver = Some(receiver.into());
        self
    }

    /// The confidence this reference's evidence supports.
    pub fn confidence(&self) -> f64 {
        self.evidence.base_confidence()
    }

    /// Whether this reference is strong enough to drive impact propagation.
    pub fn drives_impact(&self, floor: f64) -> bool {
        self.confidence() >= floor
    }
}

/// The id a within-file resolution uses before the store assigns real ones.
///
/// `vanta-parser` cannot mint store ids, and a same-file resolution is still
/// worth calling *resolved*: two declarations with the same name in one file are
/// counted, and only an unambiguous hit is reported as `Evidence::ResolvedSymbol`,
/// so the ordinal identifies exactly one declaration within its unit.
///
/// The value is a placeholder. `vanta-index` re-keys it against the store's
/// allocator; nothing may persist it as-is.
pub fn local_entity_id(ordinal: usize) -> EntityId {
    // One-based so the result is never `EntityId::PRIMARY`, which is the id
    // every real entity deliberately avoids.
    EntityId::new(0, (ordinal + 1) as u32)
}

/// Everything one file yields: the whole file as the delta engine sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrUnit {
    /// The dialect the file is written in (`"javascript"` for a `.js` file
    /// read by the TypeScript grammar). See
    /// [`GrammarSpec::dialect_overrides`](crate::grammar::GrammarSpec::dialect_overrides).
    pub language: String,
    /// Repository-relative, forward-slashed.
    pub path: String,
    pub symbols: Vec<IrSymbol>,
    pub imports: Vec<IrImport>,
    pub references: Vec<IrReference>,
    /// `content` over the raw bytes, `ast` over the structure.
    pub fingerprint: FileFingerprint,
}

impl IrUnit {
    pub fn new(
        language: impl Into<String>,
        path: impl Into<String>,
        symbols: Vec<IrSymbol>,
        imports: Vec<IrImport>,
        references: Vec<IrReference>,
        fingerprint: FileFingerprint,
    ) -> IrUnit {
        IrUnit {
            language: language.into(),
            path: path.into(),
            symbols,
            imports,
            references,
            fingerprint,
        }
    }

    /// Whether the file yielded nothing at all.
    pub fn is_empty(&self) -> bool {
        self.symbols.is_empty() && self.imports.is_empty() && self.references.is_empty()
    }

    /// A symbol by qualified name.
    pub fn symbol(&self, qualified_name: &str) -> Option<&IrSymbol> {
        self.symbols
            .iter()
            .find(|s| s.qualified_name == qualified_name)
    }

    /// A symbol by ordinal, decoding a `local_entity_id`.
    pub fn symbol_local(&self, id: EntityId) -> Option<&IrSymbol> {
        let ordinal = id.local().checked_sub(1)? as usize;
        self.symbols.get(ordinal)
    }

    /// The name a `ResolvedSymbol` reference points at, when it resolves inside
    /// this unit.
    pub fn resolve(&self, reference: &IrReference) -> Option<&IrSymbol> {
        match &reference.evidence {
            Evidence::ResolvedSymbol { symbol } => self.symbol_local(*symbol),
            _ => None,
        }
    }

    /// The innermost declaration covering `line`.
    ///
    /// Span attribution, and the reason references carry a line at all: a
    /// parser knows *where* a name was used, and which declaration owns that
    /// line is the store's question.
    pub fn symbol_at(&self, line: u32) -> Option<&IrSymbol> {
        self.symbols
            .iter()
            .filter(|s| s.spans_line(line))
            .min_by_key(|s| s.end_line - s.start_line)
    }

    /// Every reference on `line`.
    pub fn references_on(&self, line: u32) -> impl Iterator<Item = &IrReference> {
        self.references.iter().filter(move |r| r.line == line)
    }

    /// The fingerprint of the symbol with this qualified name.
    pub fn fingerprint_of(&self, qualified_name: &str) -> Option<SymbolFingerprint> {
        self.symbol(qualified_name).map(IrSymbol::fingerprint)
    }

    /// The distinct names this file references, deduplicated.
    ///
    /// What an `Importers` edge or a coarse dependency query actually needs, and
    /// cheaper than walking `references` at every call site.
    pub fn referenced_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.references.iter().map(|r| r.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

/// Why a file produced no [`IrUnit`].
#[derive(Debug)]
pub enum IrError {
    /// No grammar claims this file's extension.
    Unsupported { path: String, extension: String },
    /// The grammar failed its ABI or digest check, so nothing was parsed.
    GrammarRejected { language: String, reason: String },
    /// A cold parse exhausted its wall-clock budget.
    BudgetExceeded { path: String, budget: Duration },
    /// An incremental re-parse exhausted its - deliberately much tighter -
    /// budget. The work is not lost: the edited tree and the content travel
    /// with the error so the caller can finish the parse off the hot path.
    Pending(Box<PendingParse>),
    /// tree-sitter produced no tree, or the file could not be read as UTF-8.
    ParseFailed { path: String, detail: String },
}

impl IrError {
    /// Whether retrying could plausibly succeed.
    ///
    /// A budget expiry is the same shape as a transient failure: the work is
    /// valid, it just needs somewhere cheaper to run.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            IrError::BudgetExceeded { .. } | IrError::ParseFailed { .. }
        )
    }

    /// The unfinished parse this error is carrying, if it is carrying one.
    pub fn pending(&self) -> Option<&PendingParse> {
        match self {
            IrError::Pending(pending) => Some(pending),
            _ => None,
        }
    }

    /// Take the unfinished parse out of this error.
    pub fn into_pending(self) -> Option<PendingParse> {
        match self {
            IrError::Pending(pending) => Some(*pending),
            _ => None,
        }
    }
}

impl fmt::Display for IrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrError::Unsupported { path, extension } => {
                write!(f, "no grammar for .{} ({})", extension, path)
            }
            IrError::GrammarRejected { language, reason } => {
                write!(f, "grammar for {} rejected: {}", language, reason)
            }
            IrError::BudgetExceeded { path, budget } => {
                write!(f, "{} gave up on a parse after {:?}", path, budget)
            }
            IrError::Pending(_) => write!(
                f,
                "a parse budget expired; the work needs a background parse"
            ),
            IrError::ParseFailed { path, detail } => {
                write!(f, "could not parse {}: {}", path, detail)
            }
        }
    }
}

impl std::error::Error for IrError {}

impl From<vanta_core::VantaError> for IrError {
    fn from(error: vanta_core::VantaError) -> IrError {
        match error {
            vanta_core::VantaError::GrammarRejected { language, reason } => {
                IrError::GrammarRejected { language, reason }
            }
            // Everything else - an unresolvable extension in particular - is
            // reported verbatim rather than reverse-engineered into a variant:
            // `parse.rs` knows the path and the extension, so it builds the
            // precise error itself rather than parsing one back out of a
            // message.
            other => IrError::ParseFailed {
                path: String::new(),
                detail: other.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::Level;

    fn symbol(name: &str, kind: SymbolKind) -> IrSymbol {
        IrSymbol::new(name, kind, 1, 2)
    }

    fn unit_for(source: &str) -> IrUnit {
        unit_for_language(
            source,
            crate::grammar::RUST,
            tree_sitter_rust::LANGUAGE.into(),
        )
    }

    fn unit_for_language(
        source: &str,
        grammar_id: &str,
        language: tree_sitter::Language,
    ) -> IrUnit {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&language).expect("grammar loads");
        let tree = parser.parse(source, None).expect("source parses");
        let ast = crate::ast_hash::ast_hash(tree.root_node(), source);
        let (symbols, imports, references) =
            crate::rules::extract(grammar_id, tree.root_node(), source);
        IrUnit::new(
            grammar_id,
            "lib.rs",
            symbols,
            imports,
            references,
            FileFingerprint::new(1, ast),
        )
    }

    // ---- the premise of the whole engine ------------------------------------

    /// A body-only edit must move `behavior` and nothing else.
    ///
    /// This is the single most important assertion in the crate. If it fails,
    /// every body edit in a repository is reported as an interface change and
    /// the delta engine wakes the symbol's entire caller set for a refactor
    /// that changed nothing observable from outside.
    #[test]
    fn a_body_only_edit_moves_behavior_and_nothing_else() {
        let before =
            unit_for("pub fn area(width: u32, height: u32) -> u32 {\n    width * height\n}\n");
        let after = unit_for(
            "pub fn area(width: u32, height: u32) -> u32 {\n    let w = width as u64;\n    let h = height as u64;\n    (w * h) as u32\n}\n",
        );

        let a = before.symbol("area").expect("area is extracted");
        let b = after.symbol("area").expect("area is still extracted");
        let (fa, fb) = (a.fingerprint(), b.fingerprint());

        assert_eq!(fa.identity, fb.identity, "identity must not move");
        assert_eq!(fa.structure, fb.structure, "structure must not move");
        assert_eq!(fa.interface, fb.interface, "interface must not move");
        assert_eq!(
            fa.dependency, fb.dependency,
            "a body edit must not move the boundary dependency set"
        );
        assert_ne!(
            fa.behavior, fb.behavior,
            "behavior is the only level that may move"
        );
        assert_eq!(
            vanta_core::classify_symbol(&fa, &fb),
            Level::Behavior,
            "the classifier must report this as strictly local"
        );
    }

    /// The same, for a body edit that introduces a new call.
    ///
    /// This is the stronger form. The callee set lives in `behavior`, not in
    /// `dependency`, so reaching for a helper instead of inlining the arithmetic
    /// is invisible to everything outside the symbol.
    #[test]
    fn a_body_edit_that_adds_a_call_still_does_not_move_dependency() {
        let before = unit_for("fn total(items: &[u32]) -> u32 {\n    1\n}\n");
        let after =
            unit_for("fn total(items: &[u32]) -> u32 {\n    items.iter().copied().sum()\n}\n");

        let fa = before.symbol("total").unwrap().fingerprint();
        let fb = after.symbol("total").unwrap().fingerprint();
        assert_eq!(fa.identity, fb.identity);
        assert_eq!(fa.structure, fb.structure);
        assert_eq!(fa.interface, fb.interface);
        assert_eq!(fa.dependency, fb.dependency);
        assert_ne!(fa.behavior, fb.behavior);
        assert_eq!(vanta_core::classify_symbol(&fa, &fb), Level::Behavior);

        // The new call is visible, just not as a boundary dependency.
        let calls: Vec<&str> = after
            .references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Call)
            .map(|r| r.name.as_str())
            .collect();
        assert!(
            calls.contains(&"iter"),
            "the new call must be recorded: {:?}",
            calls
        );
        assert!(
            calls.contains(&"sum"),
            "the new call must be recorded: {:?}",
            calls
        );
    }

    /// A signature edit must read as an interface change, not a body change.
    ///
    /// Two declared types rather than `u32` and `u64`, because the property under
    /// test is that *the type node* is unchanged while its *name* is not - and a
    /// built-in type can move between grammar kinds across a release.
    #[test]
    fn a_signature_edit_is_an_interface_change() {
        let before = unit_for(
            "struct Alpha;\nstruct Config;\nstruct Beta;\n\nfn pick(c: Config) -> Alpha {\n    c.size()\n}\n",
        );
        let after = unit_for(
            "struct Alpha;\nstruct Config;\nstruct Beta;\n\nfn pick(c: Config) -> Beta {\n    c.size()\n}\n",
        );
        let fa = before.symbol("pick").unwrap().fingerprint();
        let fb = after.symbol("pick").unwrap().fingerprint();
        assert_eq!(fa.identity, fb.identity, "it is still the same symbol");
        assert_eq!(fa.structure, fb.structure, "the shape is identical");
        assert_ne!(fa.interface, fb.interface);
        assert_eq!(
            vanta_core::classify_symbol(&fa, &fb),
            Level::Interface,
            "a caller must be woken"
        );
    }

    /// Renaming a parameter is a signature change, not a shape change.
    ///
    /// `structure` folds node kinds and field names but no identifier text, so
    /// this must not report `StructuralChange` - which would wake every type
    /// user of the enclosing type rather than just the callers.
    #[test]
    fn renaming_a_parameter_is_not_a_structural_change() {
        let before = unit_for("fn total(items: &[u32]) -> u32 { 1 }\n");
        let after = unit_for("fn total(values: &[u32]) -> u32 { 1 }\n");
        let fa = before.symbol("total").unwrap().fingerprint();
        let fb = after.symbol("total").unwrap().fingerprint();
        assert_eq!(fa.structure, fb.structure);
        assert_ne!(fa.interface, fb.interface);
        assert_eq!(vanta_core::classify_symbol(&fa, &fb), Level::Interface);
    }

    /// Adding a field to a struct is a structural change.
    ///
    /// The other direction of the same boundary: a struct has no `body` in the
    /// behavioural sense - its members *are* its declaration - so a member edit
    /// has to move something or it would read as no change at all.
    #[test]
    fn adding_a_struct_field_is_a_structural_change() {
        let before = unit_for("pub struct Server {\n    pub port: u16,\n}\n");
        let after = unit_for("pub struct Server {\n    pub port: u16,\n    pub name: String,\n}\n");
        let fa = before.symbol("Server").unwrap().fingerprint();
        let fb = after.symbol("Server").unwrap().fingerprint();
        assert_eq!(fa.identity, fb.identity);
        assert_ne!(fa.structure, fb.structure, "member shape must move");
        assert_eq!(fa.behavior, 0, "a type has no behaviour fingerprint");
        assert_eq!(vanta_core::classify_symbol(&fa, &fb), Level::Structure);
    }

    /// Reformatting a body, and commenting it, changes nothing at all.
    ///
    /// The body contributes to `behavior` only as a control-flow skeleton, and
    /// the interface collapses whitespace runs - so indentation, a new blank
    /// line and a comment are all invisible at every level. This is the symbol
    /// half of the property [`crate::ast_hash`] establishes for the file.
    #[test]
    fn reformatting_a_body_leaves_the_fingerprint_identical() {
        let before = unit_for("fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n");
        let after = unit_for(
            "  fn add(a: u32, b: u32) -> u32 {\n\n        // a comment, indented differently\n        a\n            + b\n\n  }\n",
        );
        assert_eq!(
            before.symbol("add").unwrap().fingerprint(),
            after.symbol("add").unwrap().fingerprint(),
            "formatting and comments are not a change"
        );
    }

    /// `interface` collapses whitespace but does not merge tokens.
    ///
    /// Stated because it is the boundary: a signature rewrapped over four lines
    /// keeps the same interface, but a formatter that adds a trailing comma
    /// produces a genuinely different token stream and *does* move it. The file
    /// level is where a pure reformat is caught - by `FileFingerprint::ast`,
    /// which is formatting-invariant - and the delta engine stops there rather
    /// than waking anyone.
    #[test]
    fn interface_keeps_token_boundaries_but_ignores_indentation() {
        let base = unit_for("fn add(a: u32, b: u32) -> u32 { 0 }\n");
        let reindented = unit_for("\t fn add(a: u32, b: u32) -> u32 { 0 }\n");
        assert_eq!(
            base.symbol("add").unwrap().interface,
            reindented.symbol("add").unwrap().interface
        );

        let trailing_comma = unit_for("fn add(a: u32, b: u32,) -> u32 { 0 }\n");
        assert_ne!(
            base.symbol("add").unwrap().interface,
            trailing_comma.symbol("add").unwrap().interface,
            "a different token stream is a different interface"
        );
    }

    /// Reordering a file's imports must not move any symbol's dependency level.
    ///
    /// A `use` block is a set, and a set has no order: reordering one is an edit
    /// that changes no relationship in the file. The file-level AST hash *does*
    /// move, because the declaration order genuinely changed - and that is fine,
    /// because propagation stops at the symbol comparison.
    #[test]
    fn reordering_imports_does_not_move_any_dependency_level() {
        let before = unit_for("use std::fs;\nuse std::io;\n\nfn read(p: &str) -> u32 { 0 }\n");
        let after = unit_for("use std::io;\nuse std::fs;\n\nfn read(p: &str) -> u32 { 0 }\n");

        let fa = before.symbol("read").unwrap().fingerprint();
        let fb = after.symbol("read").unwrap().fingerprint();
        assert_eq!(fa, fb, "no symbol may move because two lines swapped");

        assert_ne!(
            before.fingerprint.ast, after.fingerprint.ast,
            "the file's declaration order did change, and the file level should see it"
        );
        assert_eq!(before.referenced_names(), after.referenced_names());
    }

    #[test]
    fn the_dependency_level_is_a_set_not_a_sequence() {
        let mut a = symbol("f", SymbolKind::Function);
        a.dependencies = vec!["beta".into(), "alpha".into(), "gamma".into()];
        let mut b = symbol("f", SymbolKind::Function);
        b.dependencies = vec!["gamma".into(), "beta".into(), "alpha".into()];
        assert_eq!(a.fingerprint().dependency, b.fingerprint().dependency);

        let mut reordered = symbol("f", SymbolKind::Function);
        reordered.dependencies = vec!["alpha".into(), "beta".into(), "gamma".into()];
        assert_eq!(
            a.fingerprint().dependency,
            reordered.fingerprint().dependency
        );
    }

    #[test]
    fn sorting_dependencies_canonicalises_the_stored_form() {
        let mut s = symbol("f", SymbolKind::Function);
        s.dependencies = vec![
            "gamma".into(),
            "alpha".into(),
            "alpha".into(),
            "beta".into(),
        ];
        s.sort_dependencies();
        assert_eq!(s.dependencies, vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn different_dependency_membership_moves_the_dependency_level() {
        let mut a = symbol("f", SymbolKind::Function);
        a.dependencies = vec!["alpha".into(), "beta".into()];
        let mut b = symbol("f", SymbolKind::Function);
        b.dependencies = vec!["alpha".into(), "gamma".into()];
        assert_ne!(a.fingerprint().dependency, b.fingerprint().dependency);
    }

    #[test]
    fn the_same_text_at_two_levels_does_not_collide() {
        // Domain separation: if the seeds were shared, a symbol whose interface
        // text equalled its structure text would report a level that never
        // moved.
        let mut s = symbol("f", SymbolKind::Function);
        s.interface = "fn f()".into();
        s.structure = "fn f()".into();
        let fp = s.fingerprint();
        assert_ne!(fp.interface, fp.structure);
    }

    #[test]
    fn identity_covers_name_kind_and_container() {
        let base = {
            let mut s = symbol("serve", SymbolKind::Method);
            s.container = Some("Server".into());
            s
        };
        let renamed = {
            let mut s = base.clone();
            s.name = "serve2".into();
            s
        };
        let rekinded = {
            let mut s = base.clone();
            s.kind = SymbolKind::Function;
            s
        };
        let moved = {
            let mut s = base.clone();
            s.container = Some("Client".into());
            s
        };
        let fp = base.fingerprint();
        assert_ne!(fp.identity, renamed.fingerprint().identity);
        assert_ne!(fp.identity, rekinded.fingerprint().identity);
        assert_ne!(fp.identity, moved.fingerprint().identity);
    }

    #[test]
    fn an_absent_behavior_reads_as_zero_not_as_a_hash() {
        let s = symbol("S", SymbolKind::Struct);
        assert_eq!(s.fingerprint().behavior, 0);
        assert!(!s.fingerprint().has_behavior());
        assert!(!s.has_behavior());
    }

    #[test]
    fn depth_reads_the_container_path() {
        let mut s = symbol("serve", SymbolKind::Method);
        assert_eq!(s.depth(), 0);
        s.container = Some("Server".into());
        assert_eq!(s.depth(), 1);
        s.container = Some("a.b.Server".into());
        assert_eq!(s.depth(), 3);
    }

    #[test]
    fn span_attribution_is_inclusive_at_both_ends() {
        let mut s = symbol("f", SymbolKind::Function);
        s.start_line = 10;
        s.end_line = 20;
        assert!(s.spans_line(10));
        assert!(s.spans_line(15));
        assert!(s.spans_line(20));
        assert!(!s.spans_line(9));
        assert!(!s.spans_line(21));
    }

    #[test]
    fn local_entity_ids_start_at_one_and_decode_back() {
        // Never `EntityId::PRIMARY`, which every real entity avoids.
        assert_eq!(local_entity_id(0).local(), 1);
        let unit = unit_for("fn alpha() {}\nfn beta() {}\n");
        assert_eq!(unit.symbol_local(local_entity_id(0)).unwrap().name, "alpha");
        assert_eq!(unit.symbol_local(local_entity_id(1)).unwrap().name, "beta");
        assert!(unit.symbol_local(EntityId::new(0, 99)).is_none());
        assert!(unit.symbol_local(EntityId::new(0, 0)).is_none());
    }

    #[test]
    fn a_same_file_reference_resolves_to_exactly_one_declaration() {
        let unit = unit_for("fn helper() -> u32 { 1 }\nfn caller() -> u32 { helper() }\n");
        let reference = unit
            .references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is referenced");
        assert_eq!(reference.kind, ReferenceKind::Call);
        assert!(matches!(
            reference.evidence,
            Evidence::ResolvedSymbol { .. }
        ));
        assert_eq!(unit.resolve(reference).unwrap().qualified_name, "helper");
        assert_eq!(reference.confidence(), 1.0);
    }

    #[test]
    fn a_name_declared_twice_in_one_file_is_not_claimed_as_resolved() {
        // Two same-named declarations means the reference is ambiguous, and
        // claiming a resolution would be a guess dressed as a fact.
        let unit = unit_for(
            "mod a { pub fn helper() {} }\nmod b { pub fn helper() {} }\nfn caller() { a::helper(); }\n",
        );
        let reference = unit
            .references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is referenced");
        assert!(
            !matches!(reference.evidence, Evidence::ResolvedSymbol { .. }),
            "an ambiguous name must not report ResolvedSymbol: {:?}",
            reference.evidence
        );
        assert!(unit.resolve(reference).is_none());
    }

    #[test]
    fn a_member_call_is_dynamic_dispatch_and_counts_its_candidates() {
        let unit = unit_for("struct Client;\nimpl Client {\n    fn send(&self) {}\n}\nfn go(c: &Client) {\n    c.send();\n}\n");
        let reference = unit
            .references
            .iter()
            .find(|r| r.name == "send")
            .expect("send is referenced");
        match &reference.evidence {
            Evidence::DynamicDispatch { candidate_count } => {
                assert_eq!(*candidate_count, 1, "one same-file `send` exists");
            }
            other => panic!(
                "a call through a receiver is not statically bound: {:?}",
                other
            ),
        }
        // Below the default floor: recorded, visible as a caveat, never used to
        // wake dependents.
        assert!(!reference.drives_impact(vanta_core::DEFAULT_CONFIDENCE_FLOOR));
    }

    #[test]
    fn span_attribution_covers_references_outside_any_declaration() {
        // A bare module-level call sits outside every extracted declaration.
        // The extractor knows the line and nothing else about ownership, so
        // that is exactly what `SpanAttribution` means: the store attributes it
        // by span once it knows what covers that line. The name itself travels
        // on the reference either way.
        let unit = unit_for_language(
            "compute()\n\ndef main():\n    print(0)\n",
            crate::grammar::PYTHON,
            tree_sitter_python::LANGUAGE.into(),
        );
        let module_level: Vec<&IrReference> = unit
            .references
            .iter()
            .filter(|r| r.name == "compute")
            .collect();
        assert_eq!(module_level.len(), 1);
        match module_level[0].evidence {
            Evidence::SpanAttribution { line } => assert_eq!(line, 1),
            ref other => panic!(
                "a module-level call has no enclosing declaration: {:?}",
                other
            ),
        }
    }

    #[test]
    fn innermost_declaration_wins_a_span_lookup() {
        let unit = unit_for(
            "struct Server;\nimpl Server {\n    fn serve(&self) {\n        let x = 1;\n    }\n}\n",
        );
        let inner = unit.symbol("Server.serve").expect("method is extracted");
        assert_eq!(
            unit.symbol_at(inner.start_line).unwrap().qualified_name,
            "Server.serve"
        );
        assert_eq!(unit.symbol_at(1).unwrap().qualified_name, "Server");
    }

    #[test]
    fn a_type_use_is_not_a_call() {
        let unit = unit_for("struct Config;\nfn load(c: Config) -> Config { c }\n");
        let types: Vec<&IrReference> = unit
            .references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse && r.name == "Config")
            .collect();
        assert!(
            !types.is_empty(),
            "the parameter and return types are type uses"
        );
        for reference in types {
            assert_ne!(reference.kind, ReferenceKind::Call);
        }
        assert!(
            !unit
                .references
                .iter()
                .any(|r| r.kind == ReferenceKind::Call && r.name == "Config"),
            "a type in a signature is not a call"
        );
    }

    #[test]
    fn errors_report_the_offending_file_and_extension() {
        let err = IrError::Unsupported {
            path: "docs/readme.md".into(),
            extension: "md".into(),
        };
        assert!(err.to_string().contains(".md"));
        assert!(err.to_string().contains("docs/readme.md"));
        assert!(
            !err.is_transient(),
            "an unclaimed extension will still be unclaimed"
        );
        assert!(IrError::BudgetExceeded {
            path: "a.rs".into(),
            budget: Duration::from_millis(1)
        }
        .is_transient());
        assert!(std::error::Error::source(&err).is_none());
    }

    #[test]
    fn a_grammar_rejection_survives_the_conversion_from_the_engine_error() {
        let err: IrError = vanta_core::VantaError::GrammarRejected {
            language: "cpp".into(),
            reason: "ABI 14 but expected 15".into(),
        }
        .into();
        match err {
            IrError::GrammarRejected { language, reason } => {
                assert_eq!(language, "cpp");
                assert!(reason.contains("ABI 14"));
            }
            other => panic!("expected GrammarRejected, got {other}"),
        }
    }
}
