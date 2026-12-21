//! Python extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`,
//! whose node kinds are kept unchanged. Two deliberate changes:
//!
//! * **An import records its module and its binding separately.** The ported
//!   extractor stored the whole statement text as both, so `from a.b import c`
//!   produced an import named `from a.b import c` - which resolves to nothing.
//! * **Base classes are inheritance, not decoration.** A decorated function is a
//!   `Decorator` edge; a subclass of something is an `Inherit` edge, and the two
//!   propagate differently.
//!
//! Python has no static types, so there is no `TypeUse` to speak of: a name in a
//! parameter list is a `ValueRead` like any other, and the binding set is what
//! keeps local parameters from becoming edges. What replaces type information is
//! `SymbolKind::Method`: a `def` directly inside a `class` body is a method and
//! the same `def` nested inside a `def` is a function, which is the same rule
//! every other language in this directory uses.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run_with, type_name, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Extract every declaration, import and reference from a Python file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run_with(source, root, visit, true)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    match node.kind() {
        "function_definition" => {
            if let Some(name) = sink.named(node, "name") {
                // Inside a `class` body this is a method; inside another `def`
                // it is a closure, and the distinction is the container.
                sink.declare(node, name, sink.callable_kind());
            }
        }
        "class_definition" => {
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Class);
                if let Some(superclasses) = node.child_by_field_name("superclasses") {
                    let source = sink.source();
                    for i in 0..superclasses.named_child_count() {
                        let Some(child) = superclasses.named_child(i as u32) else {
                            continue;
                        };
                        let named = match type_name(child, source) {
                            Some(found) if !found.is_empty() => found,
                            _ => sink.text(child),
                        };
                        if !named.is_empty() {
                            sink.reference(child, named, ReferenceKind::Inherit, false);
                        }
                    }
                }
            }
        }

        "import_statement" => {
            // `import a.b as c` / `import a, b`
            let source = sink.source();
            let Some(name_node) = node.child_by_field_name("name") else {
                return;
            };
            let mut paths = Vec::new();
            collect_import_paths(name_node, source, &mut paths);
            for (module, alias) in paths {
                sink.import(node, &module, &alias);
            }
        }

        "import_from_statement" => {
            let source = sink.source();
            let module = node
                .child_by_field_name("module_name")
                .map(|n| sink.text(n).to_string())
                .unwrap_or_default();
            // `from m import a, Role as R` puts a *separate* `name` field on the
            // statement for each binding rather than a list, so
            // `child_by_field_name("name")` only ever returns the first one and
            // every later binding was dropped. Every `name`-fielded child has to
            // be visited.
            let mut names: Vec<(String, Option<String>)> = Vec::new();
            for i in 0..node.child_count() {
                if node.field_name_for_child(i) == Some("name") {
                    if let Some(child) = node.child(i) {
                        collect_from_names(child, source, &mut names);
                    }
                }
            }
            if names.is_empty() {
                // `from . import x` where the binding is the only content: the
                // module is a relative prefix with no name of its own.
                let fallback = super::last_segment(&module);
                sink.import(node, &module, fallback);
            }
            for (bound, original) in names {
                sink.import_with_original(node, &module, &bound, original.as_deref());
            }
        }

        "assignment" => {
            // Module-level assignments are configuration/constants that the
            // rest of the file (and tests) reference by name. Locals are not
            // symbols, so only depth 0 qualifies.
            if sink.depth() == 0 {
                if let Some(left) = node.child_by_field_name("left") {
                    if left.kind() == "identifier" {
                        let name = sink.text(left).trim();
                        if !name.is_empty() {
                            sink.declare(node, name, SymbolKind::Variable);
                        }
                    }
                }
            }
        }

        "call" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    // `obj.method()`: Python resolves this at run time through
                    // the descriptor protocol, so the target is a name and not a
                    // declaration as far as a parser can tell.
                    "attribute" => {
                        if let Some(attr) = function.child_by_field_name("attribute") {
                            // `self.foo()` and `cls.foo()` have a known receiver,
                            // so a same-file lookup is evidence, not a guess.
                            // Every other `obj.foo()` keeps its receiver text so
                            // the resolver can consult the matching import.
                            let receiver = function
                                .child_by_field_name("object")
                                .map(|object| sink.text(object).to_string());
                            let dynamic =
                                !matches!(receiver.as_deref(), Some("self") | Some("cls"));
                            sink.reference_with_receiver(
                                attr,
                                sink.text(attr),
                                ReferenceKind::Call,
                                dynamic,
                                receiver.as_deref(),
                            );
                        }
                    }
                    _ => {}
                }
            }
        }

        "decorator" => {
            // `@app.route("/x")` and `@cache`. The decorator's own name, with
            // the `@` already outside this node.
            if let Some(inner) = node.named_child(0) {
                let name = match inner.kind() {
                    "call" => inner
                        .child_by_field_name("function")
                        .map(|f| sink.text(f))
                        .unwrap_or(""),
                    "identifier" | "attribute" => sink.text(inner),
                    _ => "",
                };
                if !name.is_empty() {
                    sink.reference(inner, name, ReferenceKind::Decorator, false);
                }
            }
        }

        "identifier" => {
            // A module path inside an import is a module name, not a value
            // read: `from urllib.parse import urlparse` already records the
            // module edge, and emitting `urllib` as a read leaves an
            // unresolved name whenever that package is outside the corpus.
            let mut ancestor = node.parent();
            while let Some(parent) = ancestor {
                if matches!(
                    parent.kind(),
                    "import_statement" | "import_from_statement" | "future_import_statement"
                ) {
                    return;
                }
                ancestor = parent.parent();
            }
            // `candidates.update(...)` names the attribute `update`; the call
            // arm records that as a dynamic call. It is not a value read, and
            // treating it as one produced phantom references.
            let is_attribute_name = node.parent().is_some_and(|parent| {
                parent.kind() == "attribute"
                    && parent
                        .child_by_field_name("attribute")
                        .is_some_and(|attribute| attribute.id() == node.id())
            });
            if !is_attribute_name {
                sink.value_read(node, sink.text(node));
            }
        }

        _ => {}
    }
}

/// Flatten the right-hand side of `import a.b as c, d` into `(module, local)`.
///
/// Python's `import` binds either a module or an alias of one, and the alias is
/// the name the rest of the file uses - which is the name a reference has to
/// match.
fn collect_import_paths(node: Node<'_>, source: &str, out: &mut Vec<(String, String)>) {
    let text = node.utf8_text(source.as_bytes()).unwrap_or("");
    match node.kind() {
        "aliased_import" => {
            let module = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .unwrap_or("")
                .to_string();
            let alias = node
                .child_by_field_name("alias")
                .and_then(|n| n.utf8_text(source.as_bytes()).ok())
                .unwrap_or("")
                .to_string();
            out.push((
                module.clone(),
                if alias.is_empty() {
                    super::last_segment(&module).to_string()
                } else {
                    alias
                },
            ));
            return;
        }
        "dotted_name" => {
            // `import a.b.c` binds the *top* package `a`, not `c`.
            let top = text.split('.').next().unwrap_or(text);
            out.push((text.to_string(), top.to_string()));
            return;
        }
        "identifier" => {
            out.push((text.to_string(), text.to_string()));
            return;
        }
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_import_paths(child, source, out);
        }
    }
}

/// Flatten the right-hand side of `from m import a, b as c` into the bound names.
fn collect_from_names(node: Node<'_>, source: &str, out: &mut Vec<(String, Option<String>)>) {
    let text = node.utf8_text(source.as_bytes()).unwrap_or("");
    match node.kind() {
        "aliased_import" => {
            let original = node
                .child_by_field_name("name")
                .and_then(|name| name.utf8_text(source.as_bytes()).ok())
                .map(|name| super::last_segment(name).to_string());
            if let Some(alias) = node.child_by_field_name("alias") {
                if let Ok(bound) = alias.utf8_text(source.as_bytes()) {
                    out.push((bound.to_string(), original));
                }
            } else if let Some(original) = original {
                out.push((original.clone(), Some(original)));
            }
            return;
        }
        "dotted_name" => {
            out.push((super::last_segment(text).to_string(), None));
            return;
        }
        "identifier" => {
            out.push((text.to_string(), None));
            return;
        }
        "wildcard_import" => {
            out.push(("*".to_string(), None));
            return;
        }
        "import_list" => {}
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_from_names(child, source, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::PYTHON;
    use crate::ir::Evidence;
    use crate::rules::extract;

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        extract(
            PYTHON,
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

    const SERVICE: &str = "\
import os
import os.path as ospath
from collections import OrderedDict
from .models import User, Role as R
from . import helpers

class Base:
    pass

@app.route('/users')
class UserService(Base):
    LIMIT = 10

    def __init__(self, repo):
        self.repo = repo

    def find(self, name: str) -> 'User':
        return self.repo.get(name)

    def nested(self):
        def helper():
            return 1
        return helper()

def main():
    service = UserService(os.getcwd())
    return service.find('x')
";

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVICE);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("Base", SymbolKind::Class),
            ("UserService", SymbolKind::Class),
            // Directly inside a class body: a method.
            ("UserService.__init__", SymbolKind::Method),
            ("UserService.find", SymbolKind::Method),
            ("UserService.nested", SymbolKind::Method),
            // Nested inside a method: a closure, not a method.
            ("UserService.nested.helper", SymbolKind::Function),
            ("main", SymbolKind::Function),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn imports_record_the_module_and_the_local_name() {
        let (_, imports, _) = unit(SERVICE);
        let bindings: Vec<(&str, &str)> = imports
            .iter()
            .map(|i| (i.module.as_str(), i.name.as_str()))
            .collect();
        assert!(bindings.contains(&("os", "os")), "{bindings:?}");
        assert!(
            bindings.contains(&("os.path", "ospath")),
            "an alias binds the local name: {bindings:?}"
        );
        assert!(
            bindings.contains(&("collections", "OrderedDict")),
            "{bindings:?}"
        );
        assert!(bindings.contains(&(".models", "User")), "{bindings:?}");
        assert!(bindings.contains(&(".models", "R")), "{bindings:?}");
        assert!(bindings.contains(&(".", "helpers")), "{bindings:?}");
        for import in &imports {
            // The ported extractor stored the statement text as the name, so
            // every Python import was named `from a.b import c`.
            assert!(
                !import.name.contains(' '),
                "a binding is one name, not a statement: {:?}",
                import
            );
            assert!(!import.name.is_empty(), "{:?}", import);
        }
    }

    #[test]
    fn a_base_class_is_an_inheritance_edge_not_a_decorator() {
        let (_, _, references) = unit(SERVICE);
        let inherits: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Inherit)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(inherits, vec!["Base"], "{references:?}");
        assert!(
            references
                .iter()
                .any(|r| r.kind == ReferenceKind::Decorator && r.name == "app.route"),
            "the decorator is its own kind: {references:?}"
        );
    }

    #[test]
    fn a_method_call_is_dynamic_and_a_bare_call_is_resolved() {
        let (symbols, _, references) =
            unit("def find():\n    pass\n\ndef main(c):\n    c.find()\n");
        assert_eq!(
            symbols.iter().find(|s| s.name == "find").unwrap().kind,
            SymbolKind::Function
        );
        let call = references
            .iter()
            .find(|r| r.name == "find")
            .expect("find is called");
        assert!(matches!(
            call.evidence,
            Evidence::DynamicDispatch { candidate_count: 1 }
        ));

        let (symbols, _, references) =
            unit("def helper():\n    pass\n\ndef main():\n    helper()\n");
        let bare = references
            .iter()
            .find(|r| r.name == "helper")
            .expect("helper is called");
        assert!(matches!(bare.evidence, Evidence::ResolvedSymbol { .. }));
        assert_eq!(
            symbols
                .iter()
                .find(|s| s.name == "helper")
                .unwrap()
                .qualified_name,
            "helper"
        );
    }

    #[test]
    fn python_has_no_type_uses() {
        // There is nothing to record: a Python annotation is an expression, and
        // treating it as a type use would claim information the language does
        // not have.
        let (_, _, references) =
            unit("class User: pass\n\ndef find(u: User) -> 'User':\n    return u\n");
        assert!(
            !references.iter().any(|r| r.kind == ReferenceKind::TypeUse),
            "{references:?}"
        );
        assert!(
            !references.iter().any(|r| r.name == "u"),
            "a parameter is not a reference: {references:?}"
        );
    }

    #[test]
    fn a_closure_is_a_function_whose_container_is_the_method() {
        let (symbols, _, _) = unit("class S:\n    def m(self):\n        def helper():\n            return 1\n        return helper()\n");
        let helper = symbols.iter().find(|s| s.name == "helper").unwrap();
        assert_eq!(helper.kind, SymbolKind::Function);
        assert_eq!(helper.container.as_deref(), Some("S.m"));
        assert_eq!(helper.depth(), 2);
    }

    #[test]
    fn a_module_level_assignment_is_a_module_symbol() {
        // Python cannot tell a module constant from a module-level intermediate
        // by syntax alone, but both are attributes of the module: other files
        // import them by name and an agent asks where they are defined. The
        // binding stays local, so a read of it is not a cross-file reference.
        let (symbols, _, references) = unit("LIMIT = 10\n\ndef main():\n    return LIMIT\n");
        let limit = symbols
            .iter()
            .find(|symbol| symbol.name == "LIMIT")
            .expect("a module-level assignment is a symbol");
        assert_eq!(limit.qualified_name, "LIMIT");
        assert_eq!(limit.kind, SymbolKind::Variable);
        assert!(symbols.iter().any(|symbol| symbol.name == "main"));
        assert!(
            !references.iter().any(|r| r.name == "LIMIT"),
            "{references:?}"
        );
    }

    #[test]
    fn a_local_assignment_stays_out_of_the_graph() {
        // Only depth 0 is module scope; a local is a name, not a symbol.
        let (symbols, _, _) = unit("def main():\n    limit = 10\n    return limit\n");
        assert!(
            symbols.iter().all(|symbol| symbol.name != "limit"),
            "{symbols:?}"
        );
    }

    #[test]
    fn an_attribute_name_is_not_a_value_read() {
        let (_, _, references) = unit("def f(candidates):\n    candidates.update({})\n");
        assert!(
            !references.iter().any(|reference| reference.name == "update"
                && reference.kind == ReferenceKind::ValueRead),
            "the attribute name is not a value read: {references:?}"
        );
    }

    #[test]
    fn a_call_to_a_local_callable_is_not_a_reference() {
        let (_, _, references) = unit(
            "def f():
    g = lambda: 1
    g()
",
        );
        assert!(
            !references.iter().any(|reference| reference.name == "g"),
            "a closed-over local callable is not a graph symbol: {references:?}"
        );
    }

    #[test]
    fn a_method_body_call_is_behaviour_not_a_dependency() {
        let (symbols, _, _) =
            unit("def helper():\n    pass\n\nclass S:\n    def m(self):\n        helper()\n");
        let m = symbols.iter().find(|s| s.name == "m").unwrap();
        assert!(m.dependencies.is_empty(), "{:?}", m.dependencies);
        assert!(m.has_behavior());
    }

    #[test]
    fn a_qualified_dotted_import_binds_its_top_package() {
        let (_, imports, _) = unit("import os.path\n");
        assert_eq!(imports[0].module, "os.path");
        assert_eq!(imports[0].name, "os", "`import os.path` binds `os`");
    }

    #[test]
    fn an_import_module_is_not_a_value_read() {
        // The import already records the module edge. Emitting `urllib` as a
        // read as well leaves one unresolved name per import line.
        let (_, imports, references) =
            unit("import networkx as nx\nfrom urllib.parse import urlparse\n");
        assert!(imports
            .iter()
            .any(|import| import.module == "networkx" && import.name == "nx"));
        assert!(
            !references
                .iter()
                .any(|reference| reference.name == "networkx" || reference.name == "urllib"),
            "a module path is not a value read: {references:?}"
        );
    }

    #[test]
    fn a_from_import_alias_keeps_the_original_name() {
        let (_, imports, _) = unit(
            "from graphify.reflect import reflect as _reflect, lessons_fresh as _lessons_fresh\n",
        );
        let aliased = imports
            .iter()
            .find(|import| import.name == "_reflect")
            .expect("the alias is the binding");
        assert_eq!(aliased.module, "graphify.reflect");
        assert_eq!(aliased.original.as_deref(), Some("reflect"));
    }

    #[test]
    fn spans_are_one_based_and_inclusive() {
        let (symbols, _, _) = unit("\n\ndef main():\n    return 1\n");
        let main = symbols.iter().find(|s| s.name == "main").unwrap();
        assert_eq!(main.start_line, 3);
        assert_eq!(main.end_line, 4);
    }
}
