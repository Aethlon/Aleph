//! Per-language extraction.
//!
//! Every language module contributes the same two things: a `visit` that looks
//! at one node and records what it declares, and an `extract` that starts the
//! walk. The recursion, the container stack, the reference classification and
//! the normalisation all live here, once.
//!
//! That sharing is not tidiness. Fingerprints are compared *across* languages -
//! `SymbolKind` exists so a Go method and a Rust method are the same kind - so a
//! divergence between two languages' normalisation is a divergence in what the
//! delta engine concludes. Six copies would drift.
//!
//! ## Evidence is decided in two passes
//!
//! Whether a reference is `ResolvedSymbol` depends on what the whole file
//! declares, which is not known until the walk has finished. So `visit` records
//! only what it saw, and [`Sink::finish`] decides how much to trust it:
//!
//! | what `visit` saw | evidence |
//! |---|---|
//! | a call through a receiver (`obj.m()`, `s.field()`, `self.x()`) | `DynamicDispatch { candidate_count }` - the parser saw a method *name*, not a target, and the candidate set is every declaration in this file with that name |
//! | no enclosing declaration | `SpanAttribution { line }` - the extractor knows the line and nothing else about ownership |
//! | exactly one declaration in this file with that name | `ResolvedSymbol { symbol: local ordinal }` |
//! | anything else | `NameMatch { text }` |
//!
//! The receiver rule is the one judgement worth defending. A parser has no type
//! information, so `client.fetch()` names a method that may be declared in this
//! file, in a dependency, or nowhere - and reporting it as resolved would be a
//! guess at 1.0 confidence, which is precisely how a JavaScript refactor ends
//! up looking like a codebase-wide structural event. `candidate_count` is a
//! diagnostic, not a correctness input: vanta-core already puts
//! `DynamicDispatch` below the confidence floor, so a count of 0 (every
//! candidate lives in another file) propagates exactly as little as a count of 4.
//!
//! ## Two things that are dropped on purpose
//!
//! * A `ValueRead` of a name the file declares, binds locally, or imports. A
//!   local read is not an edge, and a reference list that counts them is a count
//!   of syntax; an imported name is already an edge on the import itself.
//!   Bindings are collected by one generic pass over binding fields rather than
//!   by a per-language list, because "an identifier in a name, pattern or
//!   declarator position" means the same thing in all six grammars and a
//!   per-language list would be a place for the two to drift.
//!
//!   One asymmetry is accepted rather than papered over: Go's unaliased
//!   `import "fmt"` binds no name field, so `fmt.Println(...)` leaves a
//!   `ValueRead` for `fmt` where TypeScript's `import { ReadStream }` does not.
//!   Both end up with an `IrImport` naming the module; the extra read is a
//!   duplicate edge, not a missing one.
//! * Member and field reads. `s.config` is not a reference: the field
//!   declaration shares its spelling with the read of it, and suppressing the
//!   read along with every local variable is the wrong trade. The read is still
//!   in `behavior`, which folds every identifier token in a body - and
//!   `dependency` holds *boundary* names, which is what it is for.
//! * A `ValueRead` whose text starts where a stronger reference kind already
//!   does. The walk sees every identifier; recording `helper` three times because
//!   it appears in three node positions would make the reference list useless.

pub mod c;
pub mod cpp;
pub mod elixir;
pub mod generic;
pub mod go;
pub mod python;
pub mod rust;
pub mod typescript;

use std::collections::{BTreeSet, HashMap};

use tree_sitter::Node;
use vanta_core::{Evidence, SymbolKind};

use crate::ast_hash;
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Fields through which an identifier is being *bound* rather than read.
///
/// `path` is here because a module qualifier is not a value: `use a::b::c` and
/// `a::helper()` both put `a` in a `path` field, and the module edge is already
/// recorded by the import. Without it every `use` statement in a repository
/// would contribute a value read of the crate name.
const BINDING_FIELDS: &[&str] = &[
    "name",
    "pattern",
    "declarator",
    "alias",
    "left",
    "key",
    "attribute",
    "path",
];

/// Extract one file, given its grammar id.
///
/// The dispatcher. Each module's own `extract` is the documented entry point;
/// this exists so [`crate::parse`] can go from a registry id to symbols without
/// matching on the id a second time in every caller.
pub(crate) fn extract(
    language: &str,
    root: Node<'_>,
    source: &str,
) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    use crate::grammar::{
        BASH, C, CPP, CSHARP, DART, ELIXIR, GO, HASKELL, JAVA, JULIA, KOTLIN, LUA, OCAML,
        OCAML_INTERFACE, PHP, PYTHON, R, RUBY, RUST, SCALA, SWIFT, TYPESCRIPT, ZIG,
    };
    match language {
        RUST => rust::extract(root, source),
        TYPESCRIPT | crate::grammar::JAVASCRIPT => typescript::extract(root, source),
        PYTHON => python::extract(root, source),
        GO => go::extract(root, source),
        C => c::extract(root, source),
        CPP => cpp::extract(root, source),
        JAVA | CSHARP | RUBY | PHP | BASH | LUA | KOTLIN | SWIFT | SCALA | DART | HASKELL
        | OCAML | OCAML_INTERFACE | ZIG | R | JULIA => generic::extract(root, source),
        ELIXIR => elixir::extract(root, source),
        _ => (Vec::new(), Vec::new(), Vec::new()),
    }
}

/// Start a seeded sink and walk `root` with `visit`.
///
/// The one line every language's `extract` is, so no module can forget to seed
/// the binding set before it starts emitting references.
pub(crate) fn run(
    source: &str,
    root: Node<'_>,
    visit: fn(&mut Sink<'_>, Node<'_>),
) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run_with(source, root, visit, false)
}

/// As [`run`], with a language-specific option to drop calls to local
/// callables (Python closures/loop targets). Other languages keep their
/// existing reference contract.
pub(crate) fn run_with(
    source: &str,
    root: Node<'_>,
    visit: fn(&mut Sink<'_>, Node<'_>),
    suppress_local_calls: bool,
) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    let mut sink = Sink::new(source);
    sink.suppress_local_calls = suppress_local_calls;
    sink.collect_bindings(root);
    walk(&mut sink, root, visit);
    sink.finish()
}

/// Recurse into `node`, dispatching each one to the language's `visit`.
///
/// Every language shares this. `visit` may open a container frame for the
/// children below it, and `close_to` puts the stack back exactly where it was
/// afterwards - so a language never has to remember to unwind, which is the kind
/// of obligation six copies of a recursive walker each get subtly wrong.
///
/// The function pointer rather than a trait object: the recursion passes it down,
/// so it is a constant at every call site and the walker stays monomorphised per
/// language.
pub(crate) fn walk(sink: &mut Sink<'_>, node: Node<'_>, visit: fn(&mut Sink<'_>, Node<'_>)) {
    if ast_hash::is_comment_kind(node.kind()) {
        return;
    }
    let depth = sink.depth();
    visit(sink, node);
    let child_count = node.child_count();
    for i in 0..child_count {
        if let Some(child) = node.child(i) {
            walk(sink, child, visit);
        }
    }
    sink.close_to(depth);
}

/// Everything the per-language walkers accumulate.
///
/// Private to this module tree, and therefore reachable from each language
/// module without being public to the crate: the extractors are an
/// implementation detail behind the IR.
pub(crate) struct Sink<'a> {
    source: &'a str,
    symbols: Vec<IrSymbol>,
    imports: Vec<IrImport>,
    references: Vec<PendingReference>,
    frames: Vec<Frame>,
    /// Names this file binds locally or imports. Computed once, up front, so a
    /// `ValueRead` can be dropped at emission rather than after the fact.
    bound: BTreeSet<String>,
    /// Python: a call to a bound local/parameter is not a graph symbol.
    suppress_local_calls: bool,
    /// Byte offset of each declaration's own name node, to its ordinal.
    ///
    /// The walk passes through a declaration's name node on the way to its
    /// children, and the generic identifier arms cannot tell it apart from a
    /// reference to something else. `struct Server` reaches the
    /// `type_identifier` arm, and `Server.Serve` the `field_identifier` arm.
    ///
    /// The ordinal is what makes this precise. A flat set of offsets would also
    /// clear the *enclosing* declaration's ownership of a legitimately nested
    /// one - in C, `struct Server { struct Config *c; }` both declares `Config`
    /// and depends on it, and a flat set would drop that dependency. Pairing
    /// the offset with the ordinal lets `finish` clear the reference only when
    /// the declaration it is attributed to is the one that owns the name.
    declared_name_offsets: HashMap<usize, usize>,
}

/// A reference before its evidence is known.
struct PendingReference {
    name: String,
    line: u32,
    /// Byte offset of the referenced node, used to drop the duplicate
    /// `ValueRead` the generic walk would otherwise emit for the same token.
    start_byte: usize,
    kind: ReferenceKind,
    /// Ordinal of the enclosing declaration, if there was one.
    owner: Option<usize>,
    /// Whether it sits inside the owner's body.
    in_body: bool,
    /// Whether the site could not be bound to a single target.
    dynamic: bool,
    /// The receiver of a member call, when the grammar exposes one.
    receiver: Option<String>,
}

/// An open declaration, so its children know what they are inside.
struct Frame {
    name: String,
    /// Whether this declaration is a type, which is what makes a callable
    /// declared in it a *method* rather than a function.
    is_type: bool,
    /// Ordinal in `symbols`, or `None` for a container that is not itself a
    /// declaration we index - Rust's `impl Foo {}`, for instance.
    symbol: Option<usize>,
    /// Byte offset the body starts at. Set **only** for a callable.
    ///
    /// This single flag is what keeps a struct's field types in
    /// `dependencies`: a struct's `body` field holds its *members*, which are
    /// declarations and therefore everything a caller can bind to, not
    /// behaviour. Treating it as a body would empty out exactly the edges the
    /// dependency level exists to hold, so this is `None` for a type and nothing
    /// inside it is ever "in the body".
    body_byte: Option<usize>,
}

impl<'a> Sink<'a> {
    /// Start a walk over `source`.
    pub(crate) fn new(source: &'a str) -> Sink<'a> {
        Sink {
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
            references: Vec::new(),
            frames: Vec::new(),
            bound: BTreeSet::new(),
            suppress_local_calls: false,
            declared_name_offsets: HashMap::new(),
        }
    }

    /// Seed the local-binding set from the root node.
    ///
    /// Called by each language's `extract` before the walk, because the walk
    /// needs it to avoid emitting a `ValueRead` for every local variable in the
    /// file.
    pub(crate) fn collect_bindings(&mut self, root: Node<'_>) {
        collect_bound(root, self.source, false, &mut self.bound);
    }

    pub(crate) fn source(&self) -> &'a str {
        self.source
    }

    /// A node's text, or `""` if it does not decode.
    pub(crate) fn text(&self, node: Node<'_>) -> &'a str {
        node.utf8_text(self.source.as_bytes()).unwrap_or("")
    }

    /// A node's `name` field, if it has one.
    pub(crate) fn named(&self, node: Node<'_>, field: &str) -> Option<&'a str> {
        let child = node.child_by_field_name(field)?;
        if ast_hash::is_comment_kind(child.kind()) {
            return None;
        }
        let text = self.text(child);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// 1-based line of a node's start.
    pub(crate) fn line(&self, node: Node<'_>) -> u32 {
        node.start_position().row as u32 + 1
    }

    /// How many declarations are currently open.
    pub(crate) fn depth(&self) -> usize {
        self.frames.len()
    }

    /// Close every declaration opened past `depth`.
    pub(crate) fn close_to(&mut self, depth: usize) {
        self.frames.truncate(depth);
    }

    /// The dotted path of the enclosing declarations.
    pub(crate) fn container(&self) -> Option<String> {
        if self.frames.is_empty() {
            return None;
        }
        let mut path = String::new();
        for frame in &self.frames {
            if !path.is_empty() {
                path.push('.');
            }
            path.push_str(&frame.name);
        }
        Some(path)
    }

    /// Whether the innermost open declaration is a type.
    ///
    /// This is the whole of method detection, and it is what makes a Go method
    /// and a Rust method the same `SymbolKind`: both are a callable declared
    /// directly inside a type declaration.
    pub(crate) fn enclosing_is_type(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.is_type)
    }

    /// The kind for a callable declaration.
    pub(crate) fn callable_kind(&self) -> SymbolKind {
        if self.enclosing_is_type() {
            SymbolKind::Method
        } else {
            SymbolKind::Function
        }
    }

    /// Open a container frame for something that is not itself an indexed
    /// declaration.
    ///
    /// Rust's `impl Foo {}` is the container of `Foo`'s methods but is not a
    /// declaration VANTA indexes: giving it a symbol would make every change to
    /// any method look like a change to `Foo`.
    pub(crate) fn open_container(&mut self, name: &str, is_type: bool) {
        self.frames.push(Frame {
            name: name.to_string(),
            is_type,
            symbol: None,
            body_byte: None,
        });
    }

    /// Record a declaration and open a frame for its children.
    ///
    /// Computes the three fingerprint regions here rather than in each language,
    /// because they come from three different parts of the node and getting one
    /// of them wrong in one language is invisible until a query disagrees with
    /// itself.
    pub(crate) fn declare(&mut self, node: Node<'_>, name: &str, kind: SymbolKind) {
        if name.is_empty() {
            return;
        }
        // Mark the name node so the walk's own pass over it is not mistaken for
        // a reference. The ordinal is the symbol's index in `self.symbols`,
        // which is what `finish` compares against.
        let ordinal = self.symbols.len();
        for field in ["name", "declarator", "alias", "path"] {
            if let Some(child) = node.child_by_field_name(field) {
                self.declared_name_offsets
                    .insert(child.start_byte(), ordinal);
            }
        }

        let container = self.container();
        let qualified_name = match &container {
            Some(path) => format!("{}.{}", path, name),
            None => name.to_string(),
        };

        let body = node.child_by_field_name("body");
        let callable = kind.is_callable();

        // `interface`: the signature, whitespace-collapsed. Stops at the body.
        let header_end = body.map_or(node.end_byte(), |b| b.start_byte());
        let interface = collapse_whitespace(&self.source[node.start_byte()..header_end]);

        // `structure`: the declaration's shape, with every body pruned. A
        // container's own body is *not* pruned - a struct's members are its
        // declaration - but nested bodies are, so an edit inside one inline
        // method never moves the class.
        let structure = declaration_shape(node, callable, body);

        // `behavior`: the body as control flow and effects. Only a callable has
        // one; a type leaves the level absent rather than inventing a hash.
        let behavior = if callable {
            body.map_or_else(String::new, |b| ast_hash::skeleton(b, self.source))
        } else {
            String::new()
        };

        let start_line = self.line(node);
        let end_line = node.end_position().row as u32 + 1;
        // Only a callable has a body in the behavioural sense, and the cutoff is a
        // byte offset rather than a line: a one-line `fn f(x: Config) { x }` has a
        // body starting on the same line as its signature, and a line-granular
        // cutoff would read its own parameter type as behaviour.
        let body_byte = if callable {
            body.map(|b| b.start_byte())
        } else {
            None
        };

        let mut symbol = IrSymbol::new(name, kind, start_line, end_line);
        symbol.qualified_name = qualified_name;
        symbol.container = container;
        symbol.interface = interface;
        symbol.structure = structure;
        symbol.behavior = behavior;

        let ordinal = self.symbols.len();
        self.symbols.push(symbol);
        self.frames.push(Frame {
            name: name.to_string(),
            is_type: kind.is_type(),
            symbol: Some(ordinal),
            body_byte,
        });
    }

    /// Record a reference.
    ///
    /// `dynamic` marks a site the parser cannot bind to a single target; see the
    /// module docs for the table that turns this into evidence.
    pub(crate) fn reference(
        &mut self,
        node: Node<'_>,
        name: &str,
        kind: ReferenceKind,
        dynamic: bool,
    ) {
        self.reference_with_receiver(node, name, kind, dynamic, None)
    }

    /// Record a reference and the receiver it was written with.
    pub(crate) fn reference_with_receiver(
        &mut self,
        node: Node<'_>,
        name: &str,
        kind: ReferenceKind,
        dynamic: bool,
        receiver: Option<&str>,
    ) {
        if name.is_empty() {
            return;
        }
        let start_byte = node.start_byte();
        let frame = self.frames.last();
        let owner = frame.and_then(|f| f.symbol);
        let in_body = frame
            .and_then(|f| f.body_byte)
            .is_some_and(|body_byte| start_byte >= body_byte);
        self.references.push(PendingReference {
            name: name.to_string(),
            line: self.line(node),
            start_byte,
            kind,
            owner,
            in_body,
            dynamic,
            receiver: receiver.map(str::to_string),
        });
    }

    /// Record a value read, unless the name is something this file binds.
    ///
    /// The remaining filter - "unless the file declares it", and "unless a
    /// stronger kind already covers this text" - runs in [`Sink::finish`],
    /// because both need the finished symbol list.
    pub(crate) fn value_read(&mut self, node: Node<'_>, name: &str) {
        if self.bound.contains(name) {
            return;
        }
        self.reference(node, name, ReferenceKind::ValueRead, false);
    }

    /// Record an import, unless there is nothing to say about it.
    /// Record an import.
    ///
    /// An empty `name` is preserved rather than filled in with the module's
    /// last segment. A binding and a module are different things: `import
    /// "node:fs/promises"` brings in no name at all, and `import { writeFile as
    /// write }` binds `write`, not `writeFile`. Deriving the name from the
    /// module would make every import look like it re-exported a symbol with the
    /// module's own name, and the index would then resolve a reference that does
    /// not exist in the file.
    pub(crate) fn import(&mut self, node: Node<'_>, module: &str, name: &str) {
        self.import_with_original(node, module, name, None);
    }

    /// Record an import, keeping the original name when the binding is an alias.
    pub(crate) fn import_with_original(
        &mut self,
        node: Node<'_>,
        module: &str,
        name: &str,
        original: Option<&str>,
    ) {
        if module.is_empty() && name.is_empty() {
            return;
        }
        let mut import = IrImport::new(module, name, self.line(node));
        if let Some(original) = original.filter(|original| !original.is_empty()) {
            import = import.with_original(original);
        }
        self.imports.push(import);
    }

    /// Decide evidence, attach dependencies, and canonicalise the ordering.
    pub(crate) fn finish(mut self) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        // How many declarations carry each name, and where the first one is.
        let mut declared: HashMap<&str, (u32, usize)> = HashMap::new();
        for (ordinal, symbol) in self.symbols.iter().enumerate() {
            let slot = declared.entry(symbol.name.as_str()).or_insert((0, ordinal));
            slot.0 = slot.0.saturating_add(1);
        }

        // The walk sees every identifier, including the one already recorded as
        // the callee of a call or the subject of a type use. Recording both
        // makes the reference list a count of syntax rather than a count of
        // edges, and the stronger kind always wins.
        let stronger: BTreeSet<usize> = self
            .references
            .iter()
            .filter(|r| r.kind != ReferenceKind::ValueRead)
            .map(|r| r.start_byte)
            .collect();

        let imported: BTreeSet<&str> = self
            .imports
            .iter()
            .map(|import| import.name.as_str())
            .collect();
        let mut references: Vec<IrReference> = Vec::with_capacity(self.references.len());
        for pending in &self.references {
            // A declaration is not a reference to itself. Its own name reaches
            // the generic identifier arms on the way past, and leaving it in
            // means `references` contains a `TypeUse` for the class at the line
            // that declares it - so a lookup for "where is Client referenced?"
            // returns the declaration before the `new Client()` that actually
            // uses it. Matched by node offset, so a genuine self-reference
            // (`struct Foo { f: Foo }`) is a different node and survives.
            if self.declared_name_offsets.contains_key(&pending.start_byte) {
                continue;
            }
            // A local variable, parameter or loop target that is called is a
            // callable local, not a symbol in the graph. Keep calls to names
            // this file declares or imports; drop the rest.
            if self.suppress_local_calls
                && pending.kind == ReferenceKind::Call
                && self.bound.contains(pending.name.as_str())
                && !declared.contains_key(pending.name.as_str())
                && !imported.contains(pending.name.as_str())
            {
                continue;
            }
            // A name this file declares is not a reference out of it, and a
            // name this file binds or imports is already an edge on the import.
            if pending.kind == ReferenceKind::ValueRead
                && (declared.contains_key(pending.name.as_str())
                    || stronger.contains(&pending.start_byte))
            {
                continue;
            }
            let evidence = if pending.dynamic {
                Evidence::DynamicDispatch {
                    candidate_count: declared.get(pending.name.as_str()).map_or(0, |(n, _)| *n),
                }
            } else if pending.owner.is_none() {
                Evidence::SpanAttribution { line: pending.line }
            } else {
                match declared.get(pending.name.as_str()) {
                    Some((1, ordinal)) => Evidence::ResolvedSymbol {
                        symbol: crate::ir::local_entity_id(*ordinal),
                    },
                    _ => Evidence::NameMatch {
                        text: pending.name.clone(),
                    },
                }
            };
            let mut reference =
                IrReference::new(pending.name.clone(), pending.line, pending.kind, evidence);
            if let Some(receiver) = &pending.receiver {
                reference = reference.with_receiver(receiver.clone());
            }
            references.push(reference);
        }
        // `declared` borrows `self.symbols`, and the next loop writes to them.
        // Borrowing rules would work this out on their own, but saying so is
        // cheaper than a future edit moving the loop up a line.
        drop(declared);

        for (ordinal, symbol) in self.symbols.iter_mut().enumerate() {
            let own_name = &symbol.name;
            let mut names: Vec<&str> = self
                .references
                .iter()
                .filter(|r| r.owner == Some(ordinal) && !r.in_body)
                .map(|r| r.name.as_str())
                // A declaration's own name reaches the generic
                // `type_identifier` / `field_identifier` arms on the way past.
                // Left in, every type lists itself as its own dependency, so a
                // rename would move the `dependency` level as well as
                // `identity` and report a change twice as severe as it is.
                //
                // Filtering by name rather than by node offset is deliberate: a
                // nested declaration's name is a *real* dependency of its
                // enclosing one (`struct Server { struct Config *c; }`), and an
                // offset-based rule cannot tell that apart from the enclosing
                // declaration naming itself. `Server` cannot depend on `Server`.
                .filter(|n| *n != own_name)
                .collect();
            names.sort_unstable();
            names.dedup();
            symbol.dependencies = names.into_iter().map(str::to_string).collect();
        }

        // Source order, so two units from the same file always agree on it.
        self.symbols.sort_by(|a, b| {
            (a.start_line, &a.qualified_name).cmp(&(b.start_line, &b.qualified_name))
        });
        self.symbols.dedup_by(|a, b| {
            a.name == b.name
                && a.kind == b.kind
                && a.start_line == b.start_line
                && a.container == b.container
        });
        for symbol in &mut self.symbols {
            symbol.sort_dependencies();
        }
        self.imports
            .sort_by(|a, b| (&a.module, &a.name, a.line).cmp(&(&b.module, &b.name, b.line)));
        self.imports
            .dedup_by(|a, b| a.module == b.module && a.name == b.name);
        references.sort_by(|a, b| (a.line, &a.name, a.kind).cmp(&(b.line, &b.name, b.kind)));
        references.dedup_by(|a, b| a.line == b.line && a.name == b.name && a.kind == b.kind);

        (self.symbols, self.imports, references)
    }
}

/// The structural fingerprint input for one declaration.
///
/// Three cases, and the split is the point:
///
/// * callable - the whole declaration with its `body` field pruned at every
///   depth, so a body edit moves nothing here.
/// * container - the declaration with its own `body` field pruned, *plus* the
///   shape of that body with nested bodies pruned. The members are the
///   declaration, so they have to be here; a container whose only change is
///   inside one of its inline methods must not move.
fn declaration_shape(node: Node<'_>, callable: bool, body: Option<Node<'_>>) -> String {
    let mut shape = ast_hash::shape_without_bodies(node);
    if !callable {
        if let Some(body) = body {
            // A type's body holds its *members*, which are declarations and
            // therefore part of its structure - `struct { int a; }` and
            // `struct { int b; }` are different types. But a member may itself
            // carry a body, as a C++ class's inline method does, and that nested
            // body is behaviour rather than structure. `shape` prunes bodies at
            // every level except the one it is given, so the member list is
            // folded with each member's own body removed.
            shape.push('|');
            shape.push_str(&member_shape(body));
        }
    }
    shape
}

/// The shape of a container's body with every member body pruned.
///
/// The recursive call is what makes a class insensitive to an edit inside one
/// of its inline methods: the method node's own body is dropped, so `return 1`
/// and `return 1 + 1` fold to the same shape, while the method's *signature*
/// still folds in - so renaming a method still moves the class.
fn member_shape(body: Node<'_>) -> String {
    ast_hash::shape_with_bodies_pruned(body)
}

/// The declared name at the bottom of a type expression.
///
/// `Vec<T>` and `crate::foo::Bar` both declare `Vec` and `Bar`. Using the whole
/// type expression as a container name would split one type's methods across a
/// container per generic instantiation, and a Go method's receiver would stop
/// matching a Rust impl block's type.
///
/// The *innermost* name is what a container is keyed on, so every qualifier is
/// peeled. In C++ an out-of-line definition is written `void n::C::f() {}`, and
/// the container that matters is `C` - the namespace is not part of the type's
/// identity, and leaving it in gives a container no declaration anywhere can
/// match.
pub(crate) fn type_name<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    match node.kind() {
        "type_identifier" | "identifier" | "field_identifier" | "package_identifier" => {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        // A generic type names its *base*; the argument list is not part of the
        // name. `net::Base<int>` is `Base`, and recording the whole expression
        // would leave the reference unresolvable against the class it inherits
        // from. The base hangs off a `type` field in some grammars and off the
        // first named child in others, so both are tried.
        "generic_type"
        | "generic_type_with_turbofish"
        | "template_type"
        | "attribute"
        | "parameter_declaration" => node
            .child_by_field_name("type")
            .or_else(|| node.child_by_field_name("name"))
            .or_else(|| node.child_by_field_name("attribute"))
            .or_else(|| {
                // Skip any `type_arguments` sibling: the base is the first named
                // child that is not the argument list.
                let mut i = 0;
                while let Some(child) = node.named_child(i) {
                    if child.kind() != "type_arguments" {
                        return Some(child);
                    }
                    i += 1;
                }
                None
            })
            .and_then(|inner| type_name(inner, source)),
        "nested_type_identifier" => node
            .child_by_field_name("type")
            .and_then(|inner| type_name(inner, source)),
        // A qualified type is written `net::Base`, and an out-of-line member
        // definition `n::C::f`. The name that identifies the *type* is always the
        // last segment: a package or namespace qualifier is not part of any
        // type's identity, and leaving it in yields a name no declaration in the
        // workspace can match - `n::C` is not the class `C`.
        "qualified_identifier" | "scoped_identifier" | "scoped_type_identifier" => {
            // Recurse into the `name` side rather than taking its text. For a
            // generic base class - `net::Base<int>` - the name node is the whole
            // `Base<int>` expression, and reading its text puts the template
            // arguments into the type's name, which no declaration can match.
            // A plain leaf resolves directly in the arm above.
            let name = node.child_by_field_name("name");
            let resolved = name.and_then(|n| match n.kind() {
                "identifier" | "type_identifier" | "field_identifier" | "package_identifier" => n
                    .utf8_text(source.as_bytes())
                    .ok()
                    .filter(|t| !t.is_empty()),
                _ => type_name(n, source),
            });
            resolved.or_else(|| {
                node.child_by_field_name("scope")
                    .and_then(|scope| type_name(scope, source))
            })
        }
        // A pointer or reference wrapper's payload is frequently an *unnamed*
        // child: `(pointer_type (type_identifier))` has the `*` as an unnamed
        // first child and the `type_identifier` with no field name at all. Only
        // the named child carries the name, so reaching for the first child
        // returns the `*` and the type name is lost - which is what left Go's
        // `func (s *S) A()` with an unresolvable container.
        //
        // The recursion has to stop at a `function_declarator`: a function's own
        // declarator names the *function*, not the type it returns, and
        // descending through it would report a method as returning a class of
        // the same name.
        "pointer_type" | "reference_type" | "parenthesized_type" => match node.named_child(0) {
            Some(inner) if inner.kind() != "function_declarator" => type_name(inner, source),
            _ => None,
        },
        _ => None,
    }
}

/// The next step down a C or C++ declarator chain.
///
/// Not every link is a field. `parenthesized_declarator` and
/// `attributed_declarator` have no fields at all in either grammar and hang
/// their child off the front, so a field-only walk stops in the middle of
/// `int (*table)(void)` and silently loses the name.
fn declarator_chain(node: Node<'_>) -> Option<Node<'_>> {
    node.child_by_field_name("declarator")
        .or_else(|| node.child_by_field_name("name"))
        .or_else(|| match node.kind() {
            "parenthesized_declarator" | "attributed_declarator" => node.named_child(0),
            _ => None,
        })
}

/// The identifier at the bottom of a C or C++ declarator chain.
///
/// `int (*table)(void)` is a `function_declarator` around a
/// `parenthesized_declarator` around a `pointer_declarator` around an
/// `identifier`; the declaration's name is `table`. Taking the text of the
/// outermost declarator - which is what a text-matching extractor does - yields
/// `(*table)(void)` as the symbol's name, which matches no call site in the file.
pub(crate) fn declarator_name<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" | "operator_name" => {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "pointer_declarator"
        | "reference_declarator"
        | "array_declarator"
        | "init_declarator"
        | "function_declarator"
        | "qualified_identifier"
        | "parenthesized_declarator"
        | "attributed_declarator" => declarator_name(declarator_chain(node)?, source),
        // A `destructor_name` node wraps `~Server` as a unit. Taking its text
        // whole is what keeps the tilde, so a destructor and a constructor do not
        // both index under the class's own name.
        "destructor_name" => {
            let text = node.utf8_text(source.as_bytes()).ok()?;
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        _ => None,
    }
}

/// The name a C or C++ declaration declares, destructors included.
///
/// A destructor is written `~Server()` and the C++ grammar gives its
/// `function_declarator` **no** `name` field at all - the `~` and the identifier
/// are both bare tokens. So the declarator cannot be asked for a name, and the
/// declaration's own text is the only place the name appears.
///
/// Without the tilde, a constructor and its destructor would both index as
/// `Server` and the file would claim a class holds two members with one name.
pub(crate) fn declared_name(node: Node<'_>, source: &str) -> Option<String> {
    let declarator = node.child_by_field_name("declarator")?;
    let text = node.utf8_text(source.as_bytes()).unwrap_or("").trim_start();
    if let Some(rest) = text.strip_prefix('~') {
        // `~Server` - the identifier runs up to the parameter list or the
        // trailing `;`, whichever comes first.
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            return Some(format!("~{}", name));
        }
    }
    let name = declarator_name(declarator, source)?;
    Some(name.to_string())
}

/// Whether a declarator declares a callable rather than a value that holds one.
///
/// Three spellings reach a `function_declarator`, and which one it is decides
/// whether a callable exists:
///
/// * `int f(int);` - an `identifier` straight under it. A function.
/// * `int *f(void);` - a `pointer_declarator` *above* it, where the pointer is
///   the return type. Still a function: the call returns a pointer.
/// * `int (*table)(void);` - a `parenthesized_declarator` *below* it, where the
///   pointer is the thing being declared. A variable holding a function
///   pointer. Indexing it as a callable would claim one that does not exist.
///
/// So the test is on the whole chain from the outermost declarator, not on the
/// `function_declarator` node itself: reaching the name through a
/// parenthesised declarator means the name is a variable.
pub(crate) fn is_function_declarator(node: Node<'_>) -> bool {
    if node.kind() == "function_declarator" {
        // A constructor or destructor. Its `function_declarator` carries no
        // `declarator` field - the `~` and the class name are bare tokens - so the
        // chain walk below finds nothing and would report a variable. The node
        // being a `function_declarator` with an empty chain *is* the constructor
        // or destructor, and both are callable.
        return match node.child_by_field_name("declarator") {
            Some(_) => declarator_is_named_function(node),
            None => true,
        };
    }
    // A pointer/array/attributed wrapper: whether it wraps a callable depends
    // on what it wraps, so the question is asked of its inner declarator.
    if !matches!(
        node.kind(),
        "pointer_declarator"
            | "reference_declarator"
            | "array_declarator"
            | "attributed_declarator"
    ) {
        return false;
    }
    match node.child_by_field_name("declarator") {
        Some(inner) => is_function_declarator(inner),
        None => false,
    }
}

/// Whether the innermost declarator of a `function_declarator` is a plain name
/// rather than a parenthesised pointer.
///
/// A pointer that is the *return type* (`int *f(void)`) also descends through a
/// `pointer_declarator`, so the parenthesised form is the only thing that
/// distinguishes a function returning a pointer from a variable holding one.
fn declarator_is_named_function(declarator: Node<'_>) -> bool {
    let mut current = declarator.child_by_field_name("declarator");
    while let Some(node) = current {
        match node.kind() {
            // The declared name itself. `destructor_name` is a destructor: the
            // C++ grammar wraps `~Server` in its own node kind, and it is a
            // callable like any other.
            "identifier"
            | "field_identifier"
            | "operator_name"
            | "destructor_name"
            | "qualified_identifier" => return true,
            // A parenthesised declarator is how a function *pointer* is spelled,
            // so whatever is inside it is the value, not a callable.
            "parenthesized_declarator" => return false,
            "pointer_declarator"
            | "reference_declarator"
            | "array_declarator"
            | "attributed_declarator" => {
                current = node.child_by_field_name("declarator");
            }
            _ => return false,
        }
    }
    false
}

/// Collapse every run of whitespace to a single space, and trim.
///
/// Conservative on purpose. Deleting whitespace instead would make `fn f` and
/// `fnf` the same interface, which is a signature change reading as a reformat.
/// Collapsing keeps token boundaries and still makes indentation and line
/// wrapping irrelevant.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

/// The last segment of a path, under either separator.
/// The binding name a module path contributes to the importing file.
///
/// Three separator conventions have to be handled: Rust's `::`, JS/Python's
/// `/` or `.`, and C's `<...>` include brackets. Angle brackets are stripped as
/// well as split on, because `#include <vector>` binds the name `vector` and
/// not `<vector>`.
pub(crate) fn last_segment(path: &str) -> &str {
    let trimmed = path
        .trim()
        .trim_start_matches("::")
        .trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'');
    if trimmed.is_empty() {
        return path;
    }
    trimmed
        .rsplit("::")
        .next()
        .unwrap_or(trimmed)
        .rsplit(['/', '.'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
}

/// Join a path prefix and a segment.
pub(crate) fn join_path(prefix: &str, segment: &str) -> String {
    if prefix.is_empty() {
        segment.to_string()
    } else if segment.is_empty() {
        prefix.to_string()
    } else {
        format!("{}::{}", prefix, segment)
    }
}

/// Collect every name this file binds locally.
///
/// One generic pass instead of six kind lists, because the question is always
/// "is this identifier in a position that *creates* a name", and the fields that
/// answer it mean the same thing in all six grammars. A missed kind costs a
/// slightly noisy reference; a per-language list is a place for the two to
/// drift apart.
fn collect_bound(node: Node<'_>, source: &str, bound: bool, out: &mut BTreeSet<String>) {
    // Python's positional parameters carry no field name - a `def` parameter
    // list is a bare sequence of `identifier` nodes - so the parameter nodes
    // themselves have to be the binding context. The same substring covers
    // every grammar's spelling without a per-language list.
    let positional_parameters = node.kind().contains("parameter");
    let child_count = node.child_count();
    for i in 0..child_count {
        let Some(child) = node.child(i) else { continue };
        let child_is_bound = bound
            || positional_parameters
            || node
                .field_name_for_child(i)
                .is_some_and(|field| BINDING_FIELDS.contains(&field));
        if child_is_bound {
            collect_identifiers(child, source, out);
        }
        collect_bound(child, source, child_is_bound, out);
    }
}

/// Every identifier leaf under `node`.
///
/// Only declaration-site names count: a plain `identifier`, a `crate` path
/// segment, and a `type_identifier` (which is how Rust and Go spell the name of
/// a type declaration, `struct S` / `type S int`).
///
/// A `field_identifier` or `property_identifier` is deliberately excluded. It
/// shares its spelling with the *read* of the same thing - `s.name` is a
/// `field_identifier` and so is the declaration of that field - and binding it
/// would suppress the read along with the local variables. Member reads stay
/// covered by `behavior`, which folds every identifier token in a body; nothing
/// is lost, it is simply not a *boundary* name, which is all this set is for.
fn collect_identifiers(node: Node<'_>, source: &str, out: &mut BTreeSet<String>) {
    const BOUND_LEAVES: &[&str] = &["identifier", "crate", "type_identifier"];
    if BOUND_LEAVES.contains(&node.kind()) {
        if let Ok(text) = node.utf8_text(source.as_bytes()) {
            if !text.is_empty() {
                out.insert(text.to_string());
            }
        }
        return;
    }
    let child_count = node.child_count();
    for i in 0..child_count {
        if let Some(child) = node.child(i) {
            collect_identifiers(child, source, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rust(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        extract(
            "rust",
            parser.parse(source, None).unwrap().root_node(),
            source,
        )
    }

    fn names(symbols: &[IrSymbol]) -> Vec<&str> {
        symbols.iter().map(|s| s.qualified_name.as_str()).collect()
    }

    #[test]
    fn a_call_is_not_also_recorded_as_a_value_read() {
        // The generic walk sees every identifier, including the callee. Keeping
        // both would make the reference list a count of syntax.
        let (_, _, references) =
            rust("fn helper() -> u32 { 1 }\nfn caller() -> u32 { helper() }\n");
        let helper: Vec<&IrReference> = references.iter().filter(|r| r.name == "helper").collect();
        assert_eq!(helper.len(), 1, "{:?}", references);
        assert_eq!(helper[0].kind, ReferenceKind::Call);
    }

    #[test]
    fn whitespace_collapsing_keeps_token_boundaries() {
        assert_eq!(
            collapse_whitespace("  fn  f ( a : u32 )  -> u32 "),
            "fn f ( a : u32 ) -> u32"
        );
        assert_eq!(collapse_whitespace(""), "");
        assert_eq!(collapse_whitespace("\n\n\t "), "");
    }

    #[test]
    fn last_segment_handles_both_separator_styles() {
        assert_eq!(last_segment("std::collections::HashMap"), "HashMap");
        assert_eq!(last_segment("@app/server"), "server");
        assert_eq!(last_segment("<vector>"), "vector");
        assert_eq!(last_segment("solo"), "solo");
    }

    #[test]
    fn path_joining_handles_an_empty_prefix() {
        assert_eq!(join_path("", "std"), "std");
        assert_eq!(join_path("std", "io"), "std::io");
        assert_eq!(join_path("std", ""), "std");
    }

    #[test]
    fn the_walker_is_invariant_to_comments() {
        // Comments must not reach any fingerprint level, or every commented-out
        // line would read as a change. The line *span* is exempt: inserting a
        // comment genuinely moves the end of the declaration, and pretending
        // otherwise would make a symbol's stored span wrong.
        let with_comment = rust("fn a() -> u32 {\n    // note\n    1\n}\n");
        let without = rust("fn a() -> u32 {\n    1\n}\n");
        fn spans(s: &IrSymbol) -> (String, String, String, Vec<String>) {
            (
                s.interface.clone(),
                s.structure.clone(),
                s.behavior.clone(),
                s.dependencies.clone(),
            )
        }
        assert_eq!(with_comment.0.len(), without.0.len());
        for (a, b) in with_comment.0.iter().zip(without.0.iter()) {
            assert_eq!(spans(a), spans(b));
        }
    }

    #[test]
    fn every_extractor_returns_the_same_shape() {
        let (symbols, imports, references) =
            rust("use std::fs;\nfn a() -> u32 { fs::metadata(\"x\").len() as u32 }\n");
        assert_eq!(symbols.len(), 1);
        assert_eq!(imports.len(), 1);
        assert!(!references.is_empty());
    }

    #[test]
    fn binding_collection_finds_parameters_lets_and_declarations() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let source = "struct S { field: u32 }\nfn f(param: u32) -> u32 {\n    let local = param;\n    local\n}\n";
        let tree = parser.parse(source, None).unwrap();
        let mut sink = Sink::new(source);
        sink.collect_bindings(tree.root_node());
        for name in ["S", "f", "param", "local"] {
            assert!(sink.bound.contains(name), "{} should be bound", name);
        }
        // A struct field is a `field_identifier`, not an `identifier`, so it is
        // deliberately absent: it shares its spelling with the read of it, and
        // binding it would suppress every `s.field` in the file.
        assert!(!sink.bound.contains("field"), "a field is not a local");
        for name in ["u32", "as", "len"] {
            assert!(!sink.bound.contains(name), "{} should not be bound", name);
        }
    }

    #[test]
    fn a_declared_name_is_not_a_reference_out_of_the_file() {
        let (symbols, _, references) = rust("fn helper() -> u32 { 1 }\nfn caller() -> u32 { 2 }\n");
        assert_eq!(symbols.len(), 2);
        assert!(
            !references.iter().any(|r| r.name == "helper"),
            "a name this file declares is not a cross-file edge: {:?}",
            references
        );
    }

    #[test]
    fn local_reads_do_not_become_references() {
        let (_, _, references) = rust(
            "fn outer() -> u32 {\n    let local = 1;\n    let other = local + 1;\n    other\n}\n",
        );
        assert!(
            !references
                .iter()
                .any(|r| r.name == "local" || r.name == "other"),
            "locals are not edges: {:?}",
            references
        );
    }

    #[test]
    fn a_container_frame_unwinds_automatically() {
        // The `close_to` contract: a sibling after a container must not be
        // treated as being inside it.
        let (symbols, _, _) =
            rust("mod outer {\n    pub fn inner() -> u32 { 1 }\n}\n\nfn sibling() -> u32 { 2 }\n");
        assert_eq!(names(&symbols), vec!["outer", "outer.inner", "sibling"]);
    }

    #[test]
    fn type_names_see_through_generics_and_qualification() {
        let source = "impl<T> crate::store::Server<T> { fn f(&self) {} }\n";
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        let found = find_type_name(tree.root_node(), source, "impl_item");
        assert_eq!(found, Some("Server"));
    }

    /// Find the `type` field of the first `kind` node in the tree.
    fn find_type_name<'a>(node: Node<'a>, source: &'a str, kind: &str) -> Option<&'a str> {
        if node.kind() == kind {
            if let Some(t) = node.child_by_field_name("type") {
                return type_name(t, source);
            }
        }
        for i in 0..node.child_count() {
            if let Some(child) = node.child(i) {
                if let Some(found) = find_type_name(child, source, kind) {
                    return Some(found);
                }
            }
        }
        None
    }

    #[test]
    fn unknown_languages_extract_nothing_rather_than_panicking() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        // The tree is bound before the walk so the `Tree` outlives `root`;
        // `root_node()` borrows it, so dropping the tree early would not
        // compile.
        let tree = parser.parse("fn a() {}", None).unwrap();
        let (symbols, imports, references) = extract("cobol", tree.root_node(), "fn a() {}");
        assert!(symbols.is_empty() && imports.is_empty() && references.is_empty());
    }
}
