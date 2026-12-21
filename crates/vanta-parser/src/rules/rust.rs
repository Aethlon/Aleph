//! Rust extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`,
//! which a node-kind baseline diff proved still matches the 0.27 grammar. The
//! `match node.kind()` structure is kept so a grammar upgrade can be diffed
//! against it line for line. Three deliberate divergences, each a bug the port
//! would otherwise carry forward:
//!
//! * **`impl Foo {}` is a container, not a declaration.** The ported extractor
//!   pushed `impl`'s `function_item` children as methods *and* let the generic
//!   recursion find them again as file-scope functions, so every Rust method
//!   was indexed twice under two different kinds and two different containers.
//!   Here `impl_item` only opens a container frame and the recursion finds the
//!   methods once, correctly.
//! * **`use` is a tree.** `use a::{b, c as d};` binds two names; the ported
//!   extractor stored the whole statement text as both the module and the name.
//!   See [`collect_uses`].
//! * **Generic and qualified receiver types name one type.** `impl<T>
//!   crate::store::Server<T>` is a container called `Server`.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, type_name, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Extract every declaration, import and reference from a Rust file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    match node.kind() {
        "function_item" | "function_signature_item" => {
            // A callable declared inside a trait or an `impl` is a method; the
            // same declaration at module scope is a function. That is the whole
            // of method detection, and it is what makes a Rust method and a Go
            // method the same `SymbolKind`.
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, sink.callable_kind());
            }
        }
        "struct_item" => declare_named(sink, node, SymbolKind::Struct),
        "enum_item" => declare_named(sink, node, SymbolKind::Enum),
        "trait_item" => declare_named(sink, node, SymbolKind::Trait),
        // `SymbolKind` has no `Union`. Normalising it to `Struct` is what lets a
        // query for structs find one, and the distinction is not lost: `structure`
        // folds the node kind, so a union and a struct with the same name and
        // arity still fingerprint differently.
        "union_item" => declare_named(sink, node, SymbolKind::Struct),
        "type_item" => declare_named(sink, node, SymbolKind::TypeAlias),
        "const_item" => declare_named(sink, node, SymbolKind::Constant),
        "static_item" => declare_named(sink, node, SymbolKind::Constant),
        "macro_definition" => declare_named(sink, node, SymbolKind::Macro),
        "mod_item" => declare_named(sink, node, SymbolKind::Module),

        "impl_item" => {
            let source = sink.source();
            // The trait being implemented is an inheritance edge, and it is a
            // distinct edge from the type use: dropping it because the type use
            // already covers the same text would lose the relationship the
            // `Dependents` channel is built on.
            if let Some(trait_node) = node.child_by_field_name("trait") {
                if let Some(name) = type_name(trait_node, source) {
                    sink.reference(trait_node, name, ReferenceKind::Inherit, false);
                }
            }
            // Not a symbol - see the module docs. Just the container its
            // methods live in. An impl with no resolvable type still needs one,
            // or its methods read as file-scope functions.
            let label = node
                .child_by_field_name("type")
                .and_then(|t| type_name(t, source))
                .unwrap_or("<impl>");
            sink.open_container(label, true);
        }

        "use_declaration" => {
            let source = sink.source();
            let mut paths = Vec::new();
            if let Some(argument) = node.child_by_field_name("argument") {
                collect_uses(argument, source, "", &mut paths);
            }
            for (module, name) in paths {
                sink.import(node, &module, &name);
            }
        }

        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    // `a::b()` and `Type::CONST`: the last segment is the name
                    // anything can be resolved by.
                    "scoped_identifier" => {
                        if let Some(last) = function.child_by_field_name("name") {
                            sink.reference(last, sink.text(last), ReferenceKind::Call, false);
                        }
                    }
                    // `x.method()`: the parser sees a method name, not a target.
                    "field_expression" => {
                        if let Some(field) = function.child_by_field_name("field") {
                            sink.reference(field, sink.text(field), ReferenceKind::Call, true);
                        }
                    }
                    _ => {}
                }
            }
        }

        "macro_invocation" => {
            // A macro is callable (`SymbolKind::is_callable`), and `println!` is
            // reached from `format_args!` in an ordinary body, so a macro edge
            // that is dropped is an edge that cannot be recovered.
            if let Some(macro_node) = node.child_by_field_name("macro") {
                match macro_node.kind() {
                    "identifier" => sink.reference(
                        macro_node,
                        sink.text(macro_node),
                        ReferenceKind::Call,
                        false,
                    ),
                    "scoped_identifier" => {
                        if let Some(last) = macro_node.child_by_field_name("name") {
                            sink.reference(last, sink.text(last), ReferenceKind::Call, false);
                        }
                    }
                    _ => {}
                }
            }
        }

        "type_identifier" => {
            // Every type position in the grammar: parameters, return types,
            // generic arguments, casts, trait bounds, struct fields. They all
            // read as `type_identifier` at the leaf.
            sink.reference(node, sink.text(node), ReferenceKind::TypeUse, false);
        }

        "scoped_type_identifier" => {
            // `crate::store::Server`: the last segment is the resolvable name.
            if let Some(last) = node.child_by_field_name("name") {
                sink.reference(last, sink.text(last), ReferenceKind::TypeUse, false);
            }
        }

        "attribute_item" | "inner_attribute_item" => {
            // `#[tokio::main]` on a declaration. The name is the path with the
            // `#[`/`#![`/`]` decoration removed, because `#[tokio::main]` and
            // `#[main]` are different edges and both have to resolve.
            //
            // An *inner* attribute (`#![allow(...)]`) decorates the crate rather
            // than a declaration, and gets `SpanAttribution` because the walk is
            // outside every frame when it reaches one - which is exactly what
            // that evidence means.
            if let Some(inner) = node.named_child(0) {
                let name = sink
                    .text(inner)
                    .trim_start_matches('#')
                    .trim_start_matches('!')
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .trim();
                if !name.is_empty() {
                    sink.reference(inner, name, ReferenceKind::Decorator, false);
                }
            }
        }

        "identifier" => {
            // The catch-all value read. Locals and parameters were already
            // filtered out by the binding set; what survives is a name this
            // file neither declares, binds, nor imports.
            sink.value_read(node, sink.text(node));
        }

        _ => {}
    }
}

fn declare_named(sink: &mut Sink<'_>, node: Node<'_>, kind: SymbolKind) {
    if let Some(name) = sink.named(node, "name") {
        sink.declare(node, name, kind);
    }
}

/// Flatten a `use` tree into `(module path, bound name)` pairs.
///
/// A `use` declaration is a tree, not a string: `use a::{b, c as d};` binds two
/// names from one declaration, and `use a::*;` binds none by name at all.
/// Storing the declaration's text - as a text-matching extractor does - loses
/// every binding below the first brace.
fn collect_uses(node: Node<'_>, source: &str, prefix: &str, out: &mut Vec<(String, String)>) {
    let text = node.utf8_text(source.as_bytes()).unwrap_or("");
    match node.kind() {
        "use_as_clause" => {
            let path = node
                .child_by_field_name("path")
                .and_then(|p| p.utf8_text(source.as_bytes()).ok())
                .unwrap_or("");
            let alias = node
                .child_by_field_name("alias")
                .and_then(|p| p.utf8_text(source.as_bytes()).ok())
                .unwrap_or("");
            let module = super::join_path(prefix, path);
            let name = if alias.is_empty() {
                super::last_segment(&module).to_string()
            } else {
                alias.to_string()
            };
            out.push((module, name));
            return;
        }
        "scoped_use_list" => {
            let base = node
                .child_by_field_name("path")
                .and_then(|p| p.utf8_text(source.as_bytes()).ok())
                .unwrap_or("");
            let nested = super::join_path(prefix, base);
            if let Some(list) = node.child_by_field_name("list") {
                for i in 0..list.child_count() {
                    if let Some(child) = list.child(i) {
                        collect_uses(child, source, &nested, out);
                    }
                }
                return;
            }
        }
        "use_list" => {}
        "use_wildcard" => {
            // `use std::io::*` parses as `(use_wildcard (scoped_identifier ...))`
            // - the path hangs off a *child*, not off a `path` field, so reading
            // the field yields "" and the import loses its module entirely.
            // Descending into the child recovers it.
            let path = node
                .child_by_field_name("path")
                .or_else(|| node.named_child(0))
                .and_then(|p| p.utf8_text(source.as_bytes()).ok())
                .unwrap_or("");
            out.push((super::join_path(prefix, path), String::new()));
            return;
        }
        // The node's own text is the whole path, so the prefix is prepended
        // rather than descended into.
        "scoped_identifier" => {
            let full = super::join_path(prefix, text);
            out.push((full.clone(), super::last_segment(&full).to_string()));
            return;
        }
        "identifier" | "crate" | "self" | "super" | "metavariable" => {
            out.push((super::join_path(prefix, text), text.to_string()));
            return;
        }
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_uses(child, source, prefix, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::RUST;
    use crate::ir::Evidence;
    use crate::rules::extract;

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        extract(
            RUST,
            parser.parse(source, None).unwrap().root_node(),
            source,
        )
    }

    fn qualified(symbols: &[IrSymbol]) -> Vec<(&str, SymbolKind)> {
        symbols
            .iter()
            .map(|s| (s.qualified_name.as_str(), s.kind))
            .collect()
    }

    const SERVER: &str = "\
use std::collections::HashMap;
use std::{fmt, io::{Read, Write as W}};

pub struct Server {
    routes: HashMap<String, String>,
}

pub trait Handle {
    fn handle(&self, req: String) -> String;
}

impl Server {
    pub fn new() -> Self { Server { routes: HashMap::new() } }
    fn resolve(&self, path: &str) -> String { path.to_string() }
    fn nested(&self) { fn helper() -> u32 { 1 } helper(); }
}

impl fmt::Display for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, \"server\") }
}

pub fn serve(s: &Server) -> String {
    let v = s.resolve(\"/\");
    println!(\"{}\", v);
    v
}

pub const LIMIT: u32 = 10;
pub type Routes = HashMap<String, String>;
pub union Bits { a: u32, b: u32 }
mod inner { pub fn deep() -> u32 { 1 } }
";

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVER);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("Server", SymbolKind::Struct),
            ("Handle", SymbolKind::Trait),
            ("Server.new", SymbolKind::Method),
            ("Server.resolve", SymbolKind::Method),
            ("Server.nested", SymbolKind::Method),
            ("Server.nested.helper", SymbolKind::Function),
            ("Server.fmt", SymbolKind::Method),
            ("serve", SymbolKind::Function),
            ("LIMIT", SymbolKind::Constant),
            ("Routes", SymbolKind::TypeAlias),
            ("Bits", SymbolKind::Struct),
            ("inner", SymbolKind::Module),
            ("inner.deep", SymbolKind::Function),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn a_union_and_a_struct_of_the_same_shape_are_the_same_kind_but_not_the_same_shape() {
        // `SymbolKind` normalises for cross-language queries; `structure` keeps
        // the distinction within the language. Both have to work at once, and the
        // distinction has to survive normalisation *because* `structure` folds
        // the node kind.
        let (union, _, _) = unit("pub union Payload { a: u32, b: u32 }\n");
        let (structure, _, _) = unit("pub struct Payload { a: u32, b: u32 }\n");
        assert_eq!(union[0].kind, structure[0].kind);
        assert_eq!(union[0].name, structure[0].name);
        assert_ne!(union[0].structure, structure[0].structure);
    }

    #[test]
    fn a_method_is_indexed_once_and_under_the_impl_type() {
        // The bug this module's port fixes: `impl` used to also emit its
        // methods, so every one appeared twice - once as a method of the type
        // and once as a file-scope function.
        let (symbols, _, _) = unit("impl Server {\n    fn serve(&self) -> u32 { 1 }\n}\n");
        let serve: Vec<&IrSymbol> = symbols.iter().filter(|s| s.name == "serve").collect();
        assert_eq!(serve.len(), 1, "{:?}", qualified(&symbols));
        assert_eq!(serve[0].kind, SymbolKind::Method);
        assert_eq!(serve[0].container.as_deref(), Some("Server"));
    }

    #[test]
    fn a_nested_function_is_a_function_inside_a_method() {
        let (symbols, _, _) = unit("impl S {\n    fn outer(&self) {\n        fn helper() {}\n        helper();\n    }\n}\n");
        let helper = symbols.iter().find(|s| s.name == "helper").expect("helper");
        assert_eq!(helper.kind, SymbolKind::Function);
        assert_eq!(helper.container.as_deref(), Some("S.outer"));
    }

    #[test]
    fn an_impl_trait_block_names_the_trait_as_an_inheritance() {
        let (symbols, _, references) =
            unit("impl fmt::Display for Server {\n    fn fmt(&self) {}\n}\n");
        assert_eq!(
            symbols
                .iter()
                .find(|s| s.name == "fmt")
                .unwrap()
                .container
                .as_deref(),
            Some("Server"),
            "the container is the type, not the trait"
        );
        let inherit: Vec<&IrReference> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Inherit)
            .collect();
        assert_eq!(inherit.len(), 1, "{references:?}");
        assert_eq!(inherit[0].name, "Display");
    }

    #[test]
    fn a_use_tree_flattens_to_one_import_per_binding() {
        let (_, imports, _) = unit("use std::collections::HashMap;\nuse std::{fmt, io::{Read, Write as W}};\nuse std::io::*;\n");
        let bindings: Vec<(&str, &str)> = imports
            .iter()
            .map(|i| (i.module.as_str(), i.name.as_str()))
            .collect();
        assert!(
            bindings.contains(&("std::collections::HashMap", "HashMap")),
            "{bindings:?}"
        );
        assert!(bindings.contains(&("std::fmt", "fmt")), "{bindings:?}");
        assert!(
            bindings.contains(&("std::io::Read", "Read")),
            "{bindings:?}"
        );
        assert!(
            bindings.contains(&("std::io::Write", "W")),
            "an alias binds the alias: {bindings:?}"
        );
        // `use std::io::*` has no binding of its own; it is recorded as an
        // import of the module with an empty name, which the index resolves as
        // "this file depends on everything under std::io".
        assert!(
            bindings
                .iter()
                .any(|(module, name)| *module == "std::io" && name.is_empty()),
            "a glob imports the module, binding no name: {bindings:?}"
        );
        assert!(
            !bindings.iter().any(|(_, name)| *name == "*"),
            "a glob binds no name, so no name should read as `*`: {bindings:?}"
        );
    }

    #[test]
    fn a_bare_call_resolves_and_a_method_call_does_not() {
        let (_, _, references) =
            unit("fn helper() -> u32 { 1 }\nfn caller(s: &Server) -> u32 { helper() }\n");
        let helper_call = references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is called");
        assert_eq!(helper_call.kind, ReferenceKind::Call);
        assert!(matches!(
            helper_call.evidence,
            Evidence::ResolvedSymbol { .. }
        ));
        assert_eq!(helper_call.line, 2);

        let (symbols, _, references) = unit("struct Server;\nimpl Server { fn fetch(&self) {} }\nfn go(s: &Server) { s.fetch(); }\n");
        let fetch = references
            .iter()
            .find(|r| r.name == "fetch")
            .expect("fetch is called");
        assert!(matches!(fetch.evidence, Evidence::DynamicDispatch { .. }));
        assert_eq!(
            symbols
                .iter()
                .find(|s| s.name == "fetch")
                .unwrap()
                .qualified_name,
            "Server.fetch"
        );
    }

    #[test]
    fn a_type_in_a_signature_is_a_type_use_and_not_a_call() {
        let (_, _, references) = unit("struct Config;\nfn load(c: Config) -> Config { c }\n");
        let type_uses: Vec<&IrReference> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse && r.name == "Config")
            .collect();
        // One edge, not two. The parameter and the return type are two
        // occurrences of the same relationship - the signature depends on
        // `Config` - and a reference list is a set of edges, not a count of
        // syntax. Collapsing them is also what keeps a `TypeUse` in the
        // `dependency` level a set: reordering or duplicating a mention in a
        // signature must not move the fingerprint.
        assert_eq!(
            type_uses.len(),
            1,
            "both mentions are one edge: {references:?}"
        );
        assert!(
            !references.iter().any(|r| r.kind == ReferenceKind::Call),
            "nothing is called here: {references:?}"
        );
        assert!(type_uses[0].evidence.base_confidence() >= 0.95);
    }

    #[test]
    fn a_macro_call_is_a_call_edge() {
        let (_, _, references) = unit("fn serve() {\n    println!(\"hi\");\n}\n");
        let macro_call = references
            .iter()
            .find(|r| r.name == "println")
            .expect("println!");
        assert_eq!(macro_call.kind, ReferenceKind::Call);
        assert!(macro_call.line == 2, "{}", macro_call.line);
    }

    #[test]
    fn a_qualified_macro_names_its_last_segment() {
        let (_, _, references) = unit("fn f() {\n    v1::black_box!(1);\n}\n");
        assert!(
            references.iter().any(|r| r.name == "black_box"),
            "a path macro resolves by its last segment: {references:?}"
        );
    }

    #[test]
    fn a_struct_field_type_is_a_boundary_dependency_not_a_body() {
        let (symbols, _, _) = unit("struct Config;\nstruct Server {\n    config: Config,\n}\n");
        let server = symbols.iter().find(|s| s.name == "Server").expect("Server");
        assert_eq!(
            server.dependencies,
            vec!["Config".to_string()],
            "a field type is something a caller can bind to"
        );
    }

    #[test]
    fn a_call_inside_a_body_is_not_a_boundary_dependency() {
        // The contract that keeps an internal refactor from waking the symbol's
        // importers: what the body calls belongs to `behavior`.
        let (symbols, _, _) = unit("fn helper() {}\nfn caller() { helper(); }\n");
        let caller = symbols.iter().find(|s| s.name == "caller").expect("caller");
        assert!(
            caller.dependencies.is_empty(),
            "a body call is behaviour: {:?}",
            caller.dependencies
        );
        assert!(caller.has_behavior());
    }

    #[test]
    fn a_decorator_is_recorded_as_such() {
        let (_, _, references) = unit("#[tokio::main]\nasync fn serve() {}\n");
        let decorator = references
            .iter()
            .find(|r| r.kind == ReferenceKind::Decorator)
            .expect("the attribute is a decorator");
        assert_eq!(decorator.name, "tokio::main");
    }

    #[test]
    fn an_inner_attribute_still_names_its_decorator() {
        // `#![allow(...)]` decorates the crate rather than a declaration, but it
        // is still a decorator edge with the `#!` decoration stripped.
        let (_, _, references) = unit("#![allow(dead_code)]\nfn serve() {}\n");
        let decorator = references
            .iter()
            .find(|r| r.kind == ReferenceKind::Decorator)
            .expect("the inner attribute is a decorator");
        assert_eq!(decorator.name, "allow(dead_code)");
    }

    #[test]
    fn spans_are_one_based_and_inclusive() {
        let (symbols, _, _) = unit("\n\npub fn serve() -> u32 {\n    1\n}\n");
        let serve = symbols.iter().find(|s| s.name == "serve").unwrap();
        assert_eq!(serve.start_line, 3);
        assert_eq!(serve.end_line, 5);
        assert!(serve.spans_line(4));
        assert!(!serve.spans_line(6));
    }

    #[test]
    fn a_declaration_is_never_indexed_with_an_empty_name() {
        let (symbols, _, _) = unit("impl Server { }\nfn _() {}\n");
        assert_eq!(symbols.len(), 1, "{:?}", qualified(&symbols));
        assert_eq!(symbols[0].name, "_");
        assert!(symbols.iter().all(|s| !s.name.is_empty()));
    }
}
