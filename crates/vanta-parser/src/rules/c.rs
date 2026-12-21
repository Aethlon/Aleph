//! C extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`.
//! Two deliberate changes, and the first is the important one:
//!
//! * **A declarator's name is the identifier at its bottom, not its text.** The
//!   ported extractor took `child_by_field_name("declarator")` and stored that
//!   node's whole text, so `int (*table)(void)` was indexed as a symbol named
//!   `(*table)(void)` and `int f(int a)` as `f(int a)`. Neither matches any call
//!   site in the file. See [`declarator_name`].
//! * **A prototype and its definition are the same kind.** The port emitted a
//!   separate `declaration` kind for prototypes. `SymbolKind` has no such
//!   variant, and a prototype declares a function just as its definition does -
//!   the difference is that there is no body to fingerprint, which is exactly
//!   what the absent `behavior` level already says.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{declared_name, is_function_declarator, run, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Extract every declaration, import and reference from a C file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

/// Record what one node declares. Also the fallback for [`super::cpp`], whose
/// grammar shares these node kinds.
pub(crate) fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    let source = sink.source();
    match node.kind() {
        "function_definition" => {
            if let Some(name) = declared_name(node, source) {
                sink.declare(node, &name, sink.callable_kind());
            }
        }

        // A prototype (`int f(int);`), a variable (`int x;`), or a typedef
        // (`typedef int MyInt;`). All three are `declaration`, and the
        // declarator is what says which.
        "declaration" | "type_definition" => {
            let declarator = node.child_by_field_name("declarator");
            let kind = match node.kind() {
                "type_definition" => SymbolKind::TypeAlias,
                _ if declarator.is_some_and(is_function_declarator) => sink.callable_kind(),
                _ => SymbolKind::Variable,
            };
            if let Some(name) = declared_name(node, source) {
                sink.declare(node, &name, kind);
            }
        }

        "struct_specifier" => declare_type(sink, node, SymbolKind::Struct),
        // `SymbolKind` has no `Union`. Normalising to `Struct` is what lets a
        // query for types find one; `structure` folds the node kind, so a union
        // and a struct with the same name and arity still differ.
        "union_specifier" => declare_type(sink, node, SymbolKind::Struct),
        "enum_specifier" => declare_type(sink, node, SymbolKind::Enum),

        "type_identifier" => {
            sink.reference(node, sink.text(node), ReferenceKind::TypeUse, false);
        }

        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    // `obj->method()`: the parser sees a member name, not a
                    // target.
                    "field_expression" => {
                        if let Some(field) = function.child_by_field_name("field") {
                            sink.reference(field, sink.text(field), ReferenceKind::Call, true);
                        }
                    }
                    _ => {}
                }
            }
        }

        "preproc_include" => {
            // The only dependency edge a C header produces, and it is literal.
            let _raw = sink.named(node, "path").unwrap_or("");
            // Two spellings for the same edge: `<stdio.h>` is a
            // `system_lib_string` and `"local.h"` a `string_literal`, both
            // under the `path` field. `Sink::named` returns `None` for a
            // `string_literal` here because the `path` field points at the
            // wrapper rather than the text, so the wrapper is unwrapped by
            // hand. Neither names a symbol, so the binding stays empty -
            // deriving one from the filename would make every include look like
            // a use of a declaration called `vector`, and `stdio.h` would
            // bind `h`.
            let path = node.child_by_field_name("path");
            let raw = match path.map(|n| n.kind()) {
                Some("system_lib_string") => sink
                    .text(path.unwrap())
                    .trim_matches(|c| c == '<' || c == '>'),
                Some("string_literal") => path
                    .and_then(|n| n.named_child(0))
                    .map_or("", |inner| sink.text(inner))
                    .trim_matches('"'),
                _ => "",
            };
            if !raw.is_empty() {
                sink.import(node, raw, "");
            }
        }

        "preproc_def" | "preproc_function_def" => {
            // `#define RETRY 3` and `#define clamp(x) ...`: a macro is callable,
            // so it is a `Macro` declaration, and a use of it is a `Call` edge.
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Macro);
            }
        }

        "identifier" => {
            sink.value_read(node, sink.text(node));
        }

        _ => {}
    }
}

/// Declare a C type specifier, if it actually defines one.
///
/// A specifier with a `body` defines the type. A specifier that is *only a
/// name* - `struct Config *c` in a parameter, `struct Config` in a field - is a
/// reference to a type defined elsewhere, and C has no way to tell the two
/// apart except by the presence of a body.
///
/// Indexing the reference form as a declaration is what made a single field
/// produce two symbols: `struct Server { struct Config *c; }` declared a
/// `Config` inside `Server`, which then took ownership of its own name, so
/// `Server` came out with no dependencies at all. It also inflates the symbol
/// count with a phantom type per forward reference, which is significant in C
/// where headers are mostly forward references.
fn declare_type(sink: &mut Sink<'_>, node: Node<'_>, kind: SymbolKind) {
    // An unnamed specifier - `typedef struct { ... } Config;` - is indexed
    // through the typedef. Indexing the specifier as well would put an empty
    // name in the index next to the real one.
    if node.child_by_field_name("name").is_none() {
        return;
    }
    if node.child_by_field_name("body").is_some() {
        if let Some(name) = sink.named(node, "name") {
            sink.declare(node, name, kind);
        }
        return;
    }

    // No body, so this is either a forward declaration or a use. A specifier at
    // statement level - `struct Config;` - declares the tag; the same specifier
    // inside a parameter list or a field is a reference to a tag declared
    // elsewhere.
    //
    // Distinguishing them by position is what stops `struct Server { struct
    // Config *c; };` from declaring a phantom `Config` *inside* `Server`, which
    // would then take ownership of its own name and leave the outer struct with
    // no dependencies at all.
    let at_declaration_position = node.parent().is_none_or(|p| {
        // `translation_unit` is the parent of a bare forward declaration
        // (`struct Config;`), and a `declaration` / `type_definition` of a
        // typedef is likewise a declaration site. Anything else - a
        // `parameter_declaration`, a `field_declaration` - is a use.
        p.kind() == "translation_unit" || p.kind() == "declaration" || p.kind() == "type_definition"
    });
    if at_declaration_position {
        if let Some(name) = sink.named(node, "name") {
            sink.declare(node, name, kind);
        }
        return;
    }
    // Nested in a parameter or a field, so this is a *use* of a tag declared
    // elsewhere. The generic `type_identifier` arm will not catch it - the
    // identifier here hangs off a `name` field, not a bare leaf - so the
    // reference is recorded explicitly. This is the only case where a tag is
    // read without being declared in this file.
    if let (Some(name), Some(id_node)) =
        (sink.named(node, "name"), node.child_by_field_name("name"))
    {
        let name = name.to_string();
        sink.reference(id_node, &name, ReferenceKind::TypeUse, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::C;
    use crate::ir::Evidence;
    use crate::rules::extract;

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_c::LANGUAGE.into())
            .unwrap();
        extract(C, parser.parse(source, None).unwrap().root_node(), source)
    }

    fn qualified(symbols: &[IrSymbol]) -> Vec<(&str, SymbolKind)> {
        symbols
            .iter()
            .map(|s| (s.qualified_name.as_str(), s.kind))
            .collect()
    }

    const SERVICE: &str = r#"
#include <stdio.h>
#include "local.h"

#define RETRIES 3
#define clamp(value, low) ((value) < (low) ? (low) : (value))

typedef struct Config Config;

struct Config {
    int port;
    const char *name;
};

union Bits {
    unsigned int as_int;
    unsigned char as_bytes[4];
};

enum Mode { FAST, SLOW };

int prototype_only(int a);

static int counter = 0;

int serve(struct Config *config) {
    int clamped = clamp(config->port, 0, RETRIES);
    helper(clamped);
    return printf("%d\n", clamped);
}
"#;

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVICE);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("RETRIES", SymbolKind::Macro),
            ("clamp", SymbolKind::Macro),
            ("Config", SymbolKind::Struct),
            ("Bits", SymbolKind::Struct),
            ("Mode", SymbolKind::Enum),
            ("prototype_only", SymbolKind::Function),
            ("counter", SymbolKind::Variable),
            ("serve", SymbolKind::Function),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn a_declarator_names_its_identifier_not_its_text() {
        // The bug the port would otherwise carry: `f(int a)` indexed as a
        // symbol named `f(int a)`, matching no call site in the file.
        let (symbols, _, _) =
            unit("int compute(int a, int b);\nint compute(int a, int b) { return a; }\n");
        let compute: Vec<&IrSymbol> = symbols.iter().filter(|s| s.name == "compute").collect();
        assert_eq!(compute.len(), 2, "{:?}", qualified(&symbols));
        assert!(compute.iter().all(|s| s.kind == SymbolKind::Function));
    }

    #[test]
    fn a_function_pointer_is_a_variable_and_a_pointer_return_is_not() {
        // Both reach a `function_declarator`; only one declares a callable.
        let (symbols, _, _) = unit("int (*table)(void);\nint *factory(void);\n");
        let table = symbols.iter().find(|s| s.name == "table").expect("table");
        assert_eq!(table.kind, SymbolKind::Variable, "`table` holds a function");
        let factory = symbols
            .iter()
            .find(|s| s.name == "factory")
            .expect("factory");
        assert_eq!(
            factory.kind,
            SymbolKind::Function,
            "a pointer return type does not make the declaration a variable"
        );
    }

    #[test]
    fn a_prototype_and_its_definition_are_the_same_kind() {
        // The difference is not the kind but the behaviour level: a prototype has
        // no body, so there is nothing to fingerprint.
        let (symbols, _, _) = unit("int f(int a);\nint f(int a) { return a; }\n");
        let prototype = symbols
            .iter()
            .find(|s| s.start_line == 1)
            .expect("prototype");
        let definition = symbols
            .iter()
            .find(|s| s.start_line == 2)
            .expect("definition");
        assert_eq!(prototype.kind, definition.kind);
        assert!(!prototype.has_behavior(), "a prototype has no body");
        assert!(definition.has_behavior());
    }

    #[test]
    fn includes_record_the_header_path() {
        let (_, imports, _) = unit(SERVICE);
        let modules: Vec<&str> = imports.iter().map(|i| i.module.as_str()).collect();
        assert!(modules.contains(&"stdio.h"), "{modules:?}");
        assert!(modules.contains(&"local.h"), "{modules:?}");
        let names: Vec<&str> = imports.iter().map(|i| i.name.as_str()).collect();
        assert!(
            names.iter().all(|n| n.is_empty()),
            "a header names no declaration, so no binding is invented: {names:?}"
        );
    }

    #[test]
    fn a_bare_call_is_resolved_and_a_member_call_is_dynamic() {
        let (symbols, _, references) = unit(
            "int helper(int a);\nint size(struct S *s);\nint serve(struct S *s) { return helper(s->size()); }\n",
        );
        assert_eq!(symbols.len(), 3);
        let helper = references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is called");
        assert_eq!(helper.kind, ReferenceKind::Call);
        assert!(matches!(helper.evidence, Evidence::ResolvedSymbol { .. }));
        let member = references
            .iter()
            .find(|r| r.name == "size")
            .expect("a member call");
        assert_eq!(member.kind, ReferenceKind::Call);
        assert!(matches!(
            member.evidence,
            Evidence::DynamicDispatch { candidate_count: 1 }
        ));
    }

    #[test]
    fn a_parameter_type_is_a_type_use_and_not_a_call() {
        let (symbols, _, references) =
            unit("struct Config;\nint serve(struct Config *c) { return 0; }\n");
        let config = symbols.iter().find(|s| s.name == "Config").unwrap();
        // Two type uses, not one: the forward declaration on line 1 and the
        // parameter's use on line 2 both name the tag. The forward declaration
        // is recorded as a use of itself because it is the statement that
        // introduces the type - attributing it to `Config` would make the type
        // its own dependency.
        // Exactly one: the parameter's use. The forward declaration on line 1
        // introduces the tag, and a declaration is not a reference to itself -
        // counting it would make `struct Config;` look like it depends on
        // `Config`, and would put a `TypeUse` in the reference list at the line
        // that introduces the type.
        let uses: Vec<&IrReference> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse)
            .collect();
        assert_eq!(uses.len(), 1, "{references:?}");
        assert_eq!(uses[0].name, "Config");
        assert_eq!(uses[0].line, 2, "the parameter's use, not the declaration");
        // It resolves against the single declaration, so it is statically
        // resolved and clears the floor.
        assert!(
            uses[0].evidence.base_confidence() >= vanta_core::DEFAULT_CONFIDENCE_FLOOR,
            "{:?}",
            uses[0].evidence
        );
        assert!(config.container.is_none());
    }

    #[test]
    fn a_struct_field_type_is_a_boundary_dependency() {
        let (symbols, _, _) = unit("struct Config;\nstruct Server { struct Config *config; };\n");
        let server = symbols.iter().find(|s| s.name == "Server").unwrap();
        assert_eq!(server.kind, SymbolKind::Struct);
        assert_eq!(
            server.dependencies,
            vec!["Config".to_string()],
            "a field type is something a caller binds to"
        );
    }

    #[test]
    fn a_union_is_a_struct_that_still_fingerprints_differently() {
        let (union, _, _) = unit("union Payload { int a; int b; };\n");
        let (structure, _, _) = unit("struct Payload { int a; int b; };\n");
        assert_eq!(union[0].kind, structure[0].kind);
        assert_ne!(union[0].structure, structure[0].structure);
    }

    #[test]
    fn a_body_call_is_behaviour_not_a_dependency() {
        let (symbols, _, _) = unit("int helper(int a);\nint serve(void) { return helper(1); }\n");
        let serve = symbols.iter().find(|s| s.name == "serve").unwrap();
        assert!(serve.dependencies.is_empty(), "{:?}", serve.dependencies);
        assert!(serve.has_behavior());
    }

    #[test]
    fn a_macro_use_is_a_call_edge() {
        let (_, _, references) = unit("#define clamp(v) (v)\nint f(int a) { return clamp(a); }\n");
        let call = references
            .iter()
            .find(|r| r.name == "clamp")
            .expect("clamp is used");
        assert_eq!(call.kind, ReferenceKind::Call);
        assert!(matches!(call.evidence, Evidence::ResolvedSymbol { .. }));
    }

    #[test]
    fn an_anonymous_type_is_not_indexed_under_an_empty_name() {
        let (symbols, _, _) = unit("typedef struct { int a; } Config;\n");
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].name, "Config");
        assert_eq!(symbols[0].kind, SymbolKind::TypeAlias);
    }

    #[test]
    fn spans_are_one_based_and_inclusive() {
        let (symbols, _, _) = unit("int f(void)\n{\n    return 0;\n}\n");
        let f = symbols.iter().find(|s| s.name == "f").unwrap();
        assert_eq!(f.start_line, 1);
        assert_eq!(f.end_line, 4);
    }
}
