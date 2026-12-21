//! Go extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`.
//! The node kinds change where they had to: the port matched `type_declaration`
//! and reached into `child(0)`, which works until a `const` block or a second
//! spec appears. Here `type_spec` and `type_alias` are matched directly, because
//! the 0.27 grammar gives each its own `name` field. Three deliberate changes:
//!
//! * **A method's container is its receiver.** `func (s *Server) Serve()` is a
//!   method of `Server`, and the receiver is the only place that says so. The
//!   rule that makes a Rust method a method - "a callable declared inside a
//!   type" - cannot work in Go, because there is no enclosing type syntax, so the
//!   receiver has to open the container explicitly. The pointer marker is
//!   stripped: `*Server` and `Server` are the same type.
//! * **Imports record their path.** The ported extractor stored the whole
//!   `import (...)` block as both the module and the name, so a grouped import
//!   produced one unusable edge instead of one per module.
//! * **Embedding is inheritance.** `io.Reader` inside an `interface` is what
//!   makes the methods available, so it is an `Inherit` edge and not a plain type
//!   use.
//!
//! Go is statically typed, so `TypeUse` edges are real here, and they are the
//! ones worth having - a language whose types are almost all package-scoped has
//! little else to build a `TypeUsers` channel out of.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, type_name, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Extract every declaration, import and reference from a Go file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    match node.kind() {
        "function_declaration" => {
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Function);
            }
        }

        "method_declaration" => {
            let source = sink.source();
            // `func (s *Server) Serve()` and `func (s Server) Serve()` are the
            // same method on the same type. The receiver's pointer marker sits
            // either on the parameter's `type` field or on the type node itself
            // depending on the grammar, so both spellings are unwrapped here -
            // a `*Server` receiver that stayed marked would put the method in a
            // container nothing can resolve, and a pointer receiver and a value
            // receiver would not match.
            let receiver = node
                .child_by_field_name("receiver")
                .and_then(|list| list.named_child(0))
                .and_then(|param| param.child_by_field_name("type"))
                .and_then(|p| type_name(p, source))
                .unwrap_or("<receiver>");
            sink.open_container(receiver, false);
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Method);
            }
        }

        "type_spec" => {
            // `type X struct {...}` and `type X interface { ... }`. The spec's
            // own `type` field is what distinguishes them, and `SymbolKind` has
            // both a `Struct` and an `Interface` to normalise onto.
            let kind = node
                .child_by_field_name("type")
                .map(|t| match t.kind() {
                    "struct_type" => SymbolKind::Struct,
                    _ => SymbolKind::Interface,
                })
                .unwrap_or(SymbolKind::TypeAlias);
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, kind);
            }
        }

        "type_alias" => {
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::TypeAlias);
            }
        }

        "type_elem" => {
            // An interface body element is either an embedding or a method
            // signature. A signature has a `name`; an embedding does not.
            if node.child_by_field_name("name").is_some() {
                return;
            }
            let source = sink.source();
            if let Some(child) = node.named_child(0) {
                // A qualified embedded interface is spelled `io.Reader` and
                // resolves to `Reader`, the type the file actually implements.
                // Recording the qualified spelling would make an embed of
                // `io.Reader` unresolvable against any declaration in the
                // workspace, and Go's dot-imports aside, a package qualifier is
                // never part of a type's own name.
                let embedded = match type_name(child, source) {
                    Some(found) if !found.is_empty() => super::last_segment(found).to_string(),
                    _ => super::last_segment(sink.text(child)).to_string(),
                };
                if !embedded.is_empty() {
                    sink.reference(child, &embedded, ReferenceKind::Inherit, false);
                }
            }
        }

        "import_spec" => {
            // The `path` field points at `interpreted_string_literal`, whose own
            // child carries the text; the wrapper's `utf8_text` would include
            // the quotes. `Sink::named` cannot unwrap it either, so the
            // `interpreted_string_literal_content` child is read directly.
            let module = node
                .child_by_field_name("path")
                .and_then(|lit| lit.named_child(0))
                .map_or("", |content| sink.text(content))
                .to_string();
            if module.is_empty() {
                return;
            }
            // Go's `name` field is the *alias*, and it is only present when the
            // import renames the package. A plain import binds the package's own
            // name, so the binding stays empty rather than being guessed.
            let alias = sink.named(node, "name").unwrap_or("");
            sink.import(node, &module, alias);
        }

        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    // `pkg.Fn()`: Go resolves this statically, but not by a
                    // parser - the `pkg` qualifier is a file-level import rather
                    // than a declaration here. Recorded as a dynamic call the
                    // index can resolve from the import edge, which is why it is
                    // not silently dropped.
                    "selector_expression" => {
                        if let Some(field) = function.child_by_field_name("field") {
                            sink.reference(field, sink.text(field), ReferenceKind::Call, true);
                        }
                    }
                    _ => {}
                }
            }
        }

        "type_identifier" => {
            // Every type position: parameters, results, struct fields, embedded
            // types, conversions. All of them read as `type_identifier`.
            sink.reference(node, sink.text(node), ReferenceKind::TypeUse, false);
        }

        "identifier" => {
            sink.value_read(node, sink.text(node));
        }

        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::GO;
    use crate::ir::Evidence;
    use crate::rules::extract;

    /// Strip Go's two string-literal delimiters from an import path or a tag.
    ///
    /// Go quotes an import path with `"` or a raw string with backticks, and leaves a
    /// bare path unquoted, so all three forms have to reduce to the same text before
    /// a path is used as an identity.
    fn unquote(raw: &str) -> &str {
        raw.strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .or_else(|| {
                raw.strip_prefix('`')
                    .and_then(|rest| rest.strip_suffix('`'))
            })
            .unwrap_or(raw)
    }

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_go::LANGUAGE.into())
            .unwrap();
        extract(GO, parser.parse(source, None).unwrap().root_node(), source)
    }

    fn qualified(symbols: &[IrSymbol]) -> Vec<(&str, SymbolKind)> {
        symbols
            .iter()
            .map(|s| (s.qualified_name.as_str(), s.kind))
            .collect()
    }

    const SERVICE: &str = "\
package main

import (
\t\"fmt\"
\tal \"os/exec\"

\t\"example.com/store\"
)

const Limit = 10

type Config struct {
\tName string
\tStore *store.Client
}

type Reader interface {
\tio.Reader
\tClose() error
}

type Alias = Config

type Server struct {
\tconfig Config
}

func (s *Server) Serve(path string) (string, error) {
\tif err := s.config.Validate(); err != nil {
\t\treturn \"\", err
\t}
\treturn fmt.Sprintf(\"%s\", path), nil
}

func (s Server) String() string { return \"server\" }

func serve(cfg Config) { helper(cfg) }

func helper(c Config) {}
";

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVICE);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("Config", SymbolKind::Struct),
            ("Reader", SymbolKind::Interface),
            ("Alias", SymbolKind::TypeAlias),
            ("Server", SymbolKind::Struct),
            ("Server.Serve", SymbolKind::Method),
            ("Server.String", SymbolKind::Method),
            ("serve", SymbolKind::Function),
            ("helper", SymbolKind::Function),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn a_pointer_receiver_and_a_value_receiver_share_a_container() {
        let (symbols, _, _) = unit("type S struct{}\nfunc (s *S) A() {}\nfunc (s S) B() {}\n");
        let a = symbols.iter().find(|s| s.name == "A").unwrap();
        let b = symbols.iter().find(|s| s.name == "B").unwrap();
        assert_eq!(a.container.as_deref(), Some("S"));
        assert_eq!(
            b.container.as_deref(),
            Some("S"),
            "`*S` and `S` are the same type"
        );
        assert_eq!(a.kind, SymbolKind::Method);
        assert_eq!(b.kind, SymbolKind::Method);
    }

    #[test]
    fn a_grouped_import_block_yields_one_edge_per_module() {
        let (_, imports, _) = unit(SERVICE);
        let modules: Vec<(&str, &str)> = imports
            .iter()
            .map(|i| (i.module.as_str(), i.name.as_str()))
            .collect();
        // A plain import has no alias, so the binding is empty: Go resolves the
        // package name from the module path at compile time, and inventing one
        // here would make the index resolve a reference the file never names.
        assert!(modules.contains(&("fmt", "")), "{modules:?}");
        assert!(modules.contains(&("os/exec", "al")), "{modules:?}");
        assert!(modules.contains(&("example.com/store", "")), "{modules:?}");
        assert_eq!(
            imports.len(),
            3,
            "the ported extractor produced one: {modules:?}"
        );
    }

    #[test]
    fn an_embedded_interface_is_an_inheritance_edge_and_a_method_is_not() {
        let (_, _, references) = unit(SERVICE);
        let inherits: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Inherit)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(inherits, vec!["Reader"], "{references:?}");
        assert!(
            !inherits.contains(&"Close"),
            "an interface method signature is not inheritance: {references:?}"
        );
    }

    #[test]
    fn a_struct_field_type_is_a_type_use_and_a_boundary_dependency() {
        let (symbols, _, references) = unit(SERVICE);
        let config = symbols.iter().find(|s| s.name == "Config").unwrap();
        let uses: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse)
            .map(|r| r.name.as_str())
            .collect();
        assert!(uses.contains(&"Client"), "{uses:?}");
        assert!(
            config.dependencies.contains(&"Client".to_string()),
            "a field type is something a caller binds to: {:?}",
            config.dependencies
        );
    }

    #[test]
    fn a_package_qualified_call_is_recorded_as_dynamic_and_the_package_is_a_read() {
        let (_, _, references) = unit(SERVICE);
        let sprintf = references
            .iter()
            .find(|r| r.name == "Sprintf")
            .expect("fmt.Sprintf is called");
        assert_eq!(sprintf.kind, ReferenceKind::Call);
        assert!(matches!(sprintf.evidence, Evidence::DynamicDispatch { .. }));
        assert!(
            references.iter().any(|r| r.name == "fmt"),
            "the package qualifier is a read: {references:?}"
        );
    }

    #[test]
    fn a_bare_call_in_the_same_file_is_resolved() {
        let (symbols, _, references) = unit("func helper() {}\nfunc serve() { helper() }\n");
        assert_eq!(symbols.len(), 2);
        let call = references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is called");
        assert!(matches!(call.evidence, Evidence::ResolvedSymbol { .. }));
    }

    #[test]
    fn a_local_is_not_a_reference() {
        let (_, _, references) =
            unit("func serve() int {\n\tlocal := 1\n\tother := local + 1\n\treturn other\n}\n");
        let names: Vec<&str> = references.iter().map(|r| r.name.as_str()).collect();
        assert!(
            !names.contains(&"local"),
            "a local is not an edge: {names:?}"
        );
        assert!(
            !names.contains(&"other"),
            "a local is not an edge: {names:?}"
        );
    }

    #[test]
    fn a_const_block_is_not_extracted_as_a_declaration() {
        // The ported extractor reached into `type_declaration` with `child(0)`,
        // which is the wrong node for anything that is not a type.
        let (symbols, _, _) = unit("package main\n\nconst Limit = 10\n");
        assert!(
            symbols.iter().all(|s| s.name != "Limit"),
            "{:?}",
            qualified(&symbols)
        );
    }

    #[test]
    fn a_method_body_call_is_behaviour_not_a_dependency() {
        let (symbols, _, _) =
            unit("func helper() {}\ntype S struct{}\nfunc (s *S) M() { helper() }\n");
        let m = symbols.iter().find(|s| s.name == "M").unwrap();
        // The receiver type is a genuine boundary dependency - the method is on
        // `S`, so a change to `S` is a change to `M`'s contract. The *call*
        // inside the body is not: `helper` is reached through the body, and
        // belongs to `behavior`.
        assert!(
            !m.dependencies.contains(&"helper".to_string()),
            "a body call is behaviour: {:?}",
            m.dependencies
        );
        assert!(m.has_behavior());
    }

    #[test]
    fn unquoting_handles_both_quote_styles() {
        assert_eq!(unquote("\"fmt\""), "fmt");
        assert_eq!(unquote("`raw`"), "raw");
        assert_eq!(unquote("bare"), "bare");
    }
}
