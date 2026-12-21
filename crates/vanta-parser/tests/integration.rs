//! End-to-end tests: real files on disk, through the public API.
//!
//! The unit tests exercise the pieces; this exercises the promise. Three things
//! can only be checked with a file on disk and a second engine: that the parser
//! recovers the declarations a reader would point at, that a fingerprint belongs
//! to the content rather than to the parse that produced it, and that a change in
//! one file leaves the others alone.
//!
//! No dev-dependencies, so this reaches for nothing but `std` and the crate's own
//! public API - which is also a useful discipline: if a test here needs something
//! the facade does not expose, the facade is probably missing it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use vanta_parser::{grammar::GrammarRegistry, IrUnit, ParseEngine};

/// A unique scratch directory, removed on drop.
///
/// Hand-rolled because the crate takes no dev-dependencies, and a `tempfile`
/// here would add a build script and a lockfile entry to a workspace that has to
/// stay offline-buildable.
struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Scratch {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "vanta-parser-{}-{}-{}",
            label,
            std::process::id(),
            unique
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Scratch { path }
    }

    /// Write a file, creating its directory, and hand back its path.
    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("nested directory");
        }
        std::fs::write(&path, content).expect("write fixture");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

const RUST_SOURCE: &str = r#"use std::collections::HashMap;
use std::fmt;

pub const LIMIT: u32 = 10;

pub struct Config {
    pub retries: u32,
}

pub trait Handle {
    fn handle(&self, request: String) -> String;
}

pub struct Server {
    routes: HashMap<String, String>,
    config: Config,
}

impl Server {
    pub fn new(config: Config) -> Server {
        Server { routes: HashMap::new(), config }
    }

    pub fn resolve(&self, path: &str) -> Option<String> {
        self.routes.get(path).cloned()
    }

    fn audit(&self) -> String {
        let mut seen = Vec::new();
        for key in self.routes.keys() {
            seen.push(key.clone());
        }
        seen.join(",")
    }
}

impl fmt::Display for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "server({})", self.config.retries)
    }
}

pub fn serve(server: &Server, path: &str) -> String {
    match server.resolve(path) {
        Some(found) => found,
        None => String::new(),
    }
}
"#;

const PYTHON_SOURCE: &str = r#"import os

from collections import OrderedDict

class Config:
    retries = 3


class Service(Base):
    LIMIT = 10

    def __init__(self, config: Config):
        self.config = config

    def find(self, name: str):
        return self.config.retries

    def nested(self):
        def helper():
            return 1
        return helper()


def main():
    service = Service(Config())
    return service.find('x')
"#;

fn engine() -> ParseEngine {
    ParseEngine::builtin().expect("the six grammars verify their ABI pins")
}

fn parse(engine: &mut ParseEngine, path: &Path) -> IrUnit {
    let content = std::fs::read_to_string(path).expect("fixture is readable");
    engine
        .parse_file(path, &content)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn qualified(unit: &IrUnit) -> Vec<&str> {
    unit.symbols
        .iter()
        .map(|s| s.qualified_name.as_str())
        .collect()
}

/// `(qualified_name, kind)` for every symbol.
///
/// Qualified, not bare: `new` alone says nothing about *which* type's method it
/// is, and a file with two same-named methods on different types would collapse
/// into one indistinguishable entry. The qualified name is also the resolution
/// key the index uses, so asserting on it is asserting on what consumers see.
fn kinds(unit: &IrUnit) -> Vec<(&str, &'static str)> {
    unit.symbols
        .iter()
        .map(|s| (s.qualified_name.as_str(), s.kind.as_str()))
        .collect()
}

#[test]
fn a_rust_file_yields_the_declarations_a_reader_would_point_at() {
    let scratch = Scratch::new("rust");
    let path = scratch.write("server.rs", RUST_SOURCE);
    let unit = parse(&mut engine(), &path);

    assert_eq!(unit.language, "rust");
    assert_eq!(
        qualified(&unit),
        vec![
            // Source order, which is the declaration order, not alphabetical.
            "LIMIT",
            "Config",
            "Handle",
            "Handle.handle",
            "Server",
            "Server.new",
            "Server.resolve",
            "Server.audit",
            "Server.fmt",
            "serve",
        ],
        "nothing duplicated, nothing missing, in source order"
    );

    let kinds = kinds(&unit);
    for (name, kind) in [
        ("Config", "struct"),
        ("Handle", "trait"),
        ("Server", "struct"),
        ("Server.new", "method"),
        ("serve", "function"),
        ("LIMIT", "constant"),
    ] {
        assert!(
            kinds.contains(&(name, kind)),
            "expected {name} as {kind}, got {kinds:?}"
        );
    }

    // Methods know their receiver; a free function does not.
    assert_eq!(
        unit.symbol("Server.audit").unwrap().container.as_deref(),
        Some("Server")
    );
    assert_eq!(unit.symbol("serve").unwrap().container, None);

    // `use` flattens to one edge per binding.
    let modules: Vec<&str> = unit.imports.iter().map(|i| i.module.as_str()).collect();
    assert!(
        modules.contains(&"std::collections::HashMap"),
        "{modules:?}"
    );
    assert!(modules.contains(&"std::fmt"), "{modules:?}");

    // A field type and a trait bound are boundary dependencies; what the body
    // calls is not.
    let server = unit.symbol("Server").unwrap();
    assert!(
        server.dependencies.contains(&"HashMap".to_string()),
        "{:?}",
        server.dependencies
    );
    assert!(
        server.dependencies.contains(&"Config".to_string()),
        "{:?}",
        server.dependencies
    );
    assert!(
        !server.dependencies.contains(&"join".to_string()),
        "a body call is behaviour, not a dependency: {:?}",
        server.dependencies
    );
    // A trait's own dependency set is its *boundary*, and a trait's boundary is
    // its supertraits plus its generic parameters - not the types its methods
    // happen to mention. `Handle::handle` is a separate declaration with its own
    // boundary, and it is that one which names `String`. Attributing a method's
    // signature types to the trait would make every trait with a `String` in it
    // depend on `String`, which is a much broader edge than the signature is.
    let trait_handle = unit.symbol("Handle").unwrap();
    assert!(
        !trait_handle.dependencies.contains(&"String".to_string()),
        "a trait does not inherit its methods' signature types: {:?}",
        trait_handle.dependencies
    );
    let method_handle = unit.symbol("Handle.handle").unwrap();
    assert!(
        method_handle.dependencies.contains(&"String".to_string()),
        "the method's own signature names String: {:?}",
        method_handle.dependencies
    );
}

#[test]
fn a_python_file_yields_the_declarations_a_reader_would_point_at() {
    let scratch = Scratch::new("python");
    let path = scratch.write("service.py", PYTHON_SOURCE);
    let unit = parse(&mut engine(), &path);

    assert_eq!(unit.language, "python");
    assert_eq!(
        qualified(&unit),
        vec![
            "Config",
            "Service",
            "Service.__init__",
            "Service.find",
            "Service.nested",
            "Service.nested.helper",
            "main",
        ]
    );

    let kinds = kinds(&unit);
    assert!(kinds.contains(&("Service", "class")));
    assert!(kinds.contains(&("Service.find", "method")));
    assert!(
        kinds.contains(&("Service.nested.helper", "function")),
        "a closure inside a method is a function: {kinds:?}"
    );
    assert!(kinds.contains(&("main", "function")));

    let bindings: Vec<(&str, &str)> = unit
        .imports
        .iter()
        .map(|i| (i.module.as_str(), i.name.as_str()))
        .collect();
    assert!(bindings.contains(&("os", "os")), "{bindings:?}");
    assert!(
        bindings.contains(&("collections", "OrderedDict")),
        "{bindings:?}"
    );

    assert!(
        unit.referenced_names().contains(&"Base"),
        "`Service(Base)` names a supertype: {:?}",
        unit.referenced_names()
    );
}

#[test]
fn fingerprints_are_independent_across_files() {
    // The cross-file property the delta engine rests on: two files that declare
    // the same name are two symbols, and normalisation that makes a Go method and
    // a Rust method the same *kind* must not make them the same *symbol*.
    let scratch = Scratch::new("independent");
    let rust = parse(&mut engine(), &scratch.write("server.rs", RUST_SOURCE));
    let python = parse(&mut engine(), &scratch.write("service.py", PYTHON_SOURCE));

    let rust_config = rust.symbol("Config").unwrap().fingerprint();
    let python_config = python.symbol("Config").unwrap().fingerprint();
    assert_ne!(rust_config.identity, python_config.identity);
    assert_ne!(rust_config.structure, python_config.structure);
    assert_ne!(rust.fingerprint.ast, python.fingerprint.ast);

    let rust_new = rust.symbol("Server.new").unwrap();
    let python_init = python.symbol("Service.__init__").unwrap();
    assert_eq!(rust_new.kind, python_init.kind, "both are methods");
    assert_ne!(
        rust_new.fingerprint().identity,
        python_init.fingerprint().identity,
        "same kind, different symbol"
    );
}

#[test]
fn editing_one_file_leaves_the_others_untouched() {
    let scratch = Scratch::new("edit");
    let rust_path = scratch.write("server.rs", RUST_SOURCE);
    let python_path = scratch.write("service.py", PYTHON_SOURCE);
    let mut shared = engine();
    let before = parse(&mut shared, &rust_path);
    let python_before = parse(&mut shared, &python_path);

    // One function body, one file.
    let edited = RUST_SOURCE.replace("seen.join(\",\")", "seen.sort(); seen.join(\",\")");
    assert_ne!(edited, RUST_SOURCE, "the edit landed");
    scratch.write("server.rs", &edited);
    let after = parse(&mut shared, &rust_path);
    let python_after = parse(&mut shared, &python_path);

    // The edited symbol moves at the behaviour level and nowhere else. Checked
    // level by level rather than through the classifier, because each level is a
    // property this crate is responsible for.
    let a = before.symbol("Server.audit").unwrap().fingerprint();
    let b = after.symbol("Server.audit").unwrap().fingerprint();
    assert_eq!(a.identity, b.identity, "identity must not move");
    assert_eq!(a.structure, b.structure, "structure must not move");
    assert_eq!(a.interface, b.interface, "interface must not move");
    assert_eq!(a.dependency, b.dependency, "dependency must not move");
    assert_ne!(
        a.behavior, b.behavior,
        "behavior is the only level that may move"
    );

    for symbol in &python_before.symbols {
        assert_eq!(
            python_before.fingerprint_of(&symbol.qualified_name),
            python_after.fingerprint_of(&symbol.qualified_name),
            "{} moved because an unrelated file changed",
            symbol.qualified_name
        );
    }
    for name in ["Server.resolve", "serve", "Config", "Handle", "Server.fmt"] {
        assert_eq!(
            before.fingerprint_of(name),
            after.fingerprint_of(name),
            "{name} should not have moved"
        );
    }
}

#[test]
fn re_parsing_identical_content_yields_a_byte_identical_fingerprint() {
    // Determinism twice over: within one engine, so the tree cache is involved,
    // and across two engines, so nothing is carried in the parser.
    let scratch = Scratch::new("determinism");
    let path = scratch.write("server.rs", RUST_SOURCE);

    let mut first = engine();
    let a = parse(&mut first, &path);
    let b = parse(&mut first, &path);

    let mut second = engine();
    let c = parse(&mut second, &path);

    assert_eq!(a, b, "a cached re-parse must produce the same unit");
    assert_eq!(a, c, "a second engine must produce the same unit");

    for symbol in &a.symbols {
        assert_eq!(
            symbol.fingerprint(),
            c.fingerprint_of(&symbol.qualified_name).unwrap(),
            "{} is not deterministic",
            symbol.qualified_name
        );
    }
    assert_eq!(a.fingerprint.content, c.fingerprint.content);
    assert_eq!(a.fingerprint.ast, c.fingerprint.ast);
}

#[test]
fn a_reformat_moves_the_content_hash_and_not_the_ast_hash() {
    // The file-level counterpart of the symbol-level body test, and the reason
    // `FileFingerprint` has two levels rather than one.
    let scratch = Scratch::new("reformat");
    let path = scratch.write("server.rs", RUST_SOURCE);
    let mut shared = engine();
    let before = parse(&mut shared, &path);

    let reindented = RUST_SOURCE
        .lines()
        .map(|line| format!("        {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    scratch.write("server.rs", &reindented);
    let after = parse(&mut shared, &path);

    assert_ne!(
        before.fingerprint.content, after.fingerprint.content,
        "every byte moved"
    );
    assert_eq!(
        before.fingerprint.ast, after.fingerprint.ast,
        "the structure did not"
    );
    for symbol in &before.symbols {
        assert_eq!(
            symbol.fingerprint(),
            after.fingerprint_of(&symbol.qualified_name).unwrap(),
            "{} moved because the file was indented differently",
            symbol.qualified_name
        );
    }
}

#[test]
fn a_comment_only_edit_is_invisible() {
    let scratch = Scratch::new("comments");
    let path = scratch.write("server.rs", RUST_SOURCE);
    let mut shared = engine();
    let before = parse(&mut shared, &path);

    let documented = RUST_SOURCE.replace(
        "pub fn serve(",
        "/// Resolve a route.\n///\n/// Returns the handler's output, or empty.\npub fn serve(",
    );
    assert_ne!(documented, RUST_SOURCE);
    scratch.write("server.rs", &documented);
    let after = parse(&mut shared, &path);

    assert_ne!(before.fingerprint.content, after.fingerprint.content);
    assert_eq!(before.fingerprint.ast, after.fingerprint.ast);
    // The spans move - three lines were inserted above `serve` - but the set of
    // declarations does not, and a doc comment is not a declaration.
    assert_eq!(
        qualified(&before),
        qualified(&after),
        "a doc comment must not invent or lose a declaration"
    );
    for name in ["Config", "Handle", "Server", "serve"] {
        assert_eq!(
            before.fingerprint_of(name).unwrap(),
            after.fingerprint_of(name).unwrap(),
            "{name} should not have moved"
        );
    }
}

#[test]
fn the_registry_routes_every_extension_it_claims() {
    let scratch = Scratch::new("routing");
    let registry = GrammarRegistry::builtin();
    let cases: &[(&str, &str)] = &[
        ("a.rs", "rust"),
        ("a.ts", "typescript"),
        ("a.tsx", "typescript"),
        ("a.js", "javascript"),
        ("a.py", "python"),
        ("a.go", "go"),
        ("a.c", "c"),
        ("a.h", "c"),
        ("a.cpp", "cpp"),
        ("a.hpp", "cpp"),
    ];
    for (name, dialect) in cases {
        let path = scratch.write(name, "");
        let (grammar_id, dialect_id) = registry
            .dialect_for_path(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(dialect_id, *dialect, "{}", name);
        assert!(!grammar_id.is_empty());

        // An empty file is still a unit with a fingerprint, not an error.
        let unit = parse(&mut engine(), &path);
        assert_eq!(unit.language, dialect_id);
        assert!(unit.is_empty(), "{}: {:?}", name, qualified(&unit));
        assert_ne!(unit.fingerprint.ast, 0);
    }
}

#[test]
fn a_file_with_no_grammar_reports_the_extension() {
    let scratch = Scratch::new("unsupported");
    let path = scratch.write("notes.md", "# not a language\n");
    let error = engine()
        .parse_file(&path, "# not a language\n")
        .expect_err("markdown has no grammar");
    assert!(error.to_string().contains(".md"), "{error}");
}
