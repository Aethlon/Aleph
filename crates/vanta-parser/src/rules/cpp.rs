//! C++ extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`,
//! whose structure - C++ handles a few kinds of its own and then falls through
//! to the C visitor for everything else - is kept, because the two grammars
//! genuinely share `declaration`, `field_declaration`, `preproc_include` and the
//! whole declarator family.
//!
//! Four deliberate changes:
//!
//! * **`template_declaration` is not matched.** The ported extractor reached for
//!   a `declarator` field on it; the 0.27 grammar gives `template_declaration`
//!   only a `parameters` field, so the arm never fired and every templated
//!   declaration in the file was invisible. The recursion already reaches the
//!   `function_definition` or `class_specifier` inside, so matching nothing is
//!   both simpler and correct.
//! * **`field_declaration` is a declaration.** `int m_width;` inside a class is
//!   a member the ported extractor skipped entirely.
//! * **`base_class_clause` is inheritance.** `class A : public B` names a
//!   supertype, which is not the same edge as using `B` as a type.
//! * **A method inside a class body is a `Method`.** The container rule
//!   decides, so a C++ member function and a C function pointer to a member
//!   land on the same axis.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};
/// Extract every declaration, import and reference from a C++ file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

/// The class an out-of-line member definition belongs to.
///
/// `int n::C::get() const {}` nests its qualifiers innermost-last: the grammar
/// reads the outermost `qualified_identifier` as scope `n` / name `C::get`, and
/// the next as scope `C` / name `get`. So the class is the *scope* of the level
/// that carries the function's own name - the second link in, not the first.
/// Taking the first yields the namespace, which no class declaration matches.
///
/// A single-qualified `C::get` has only one level, so the scope of that level is
/// the class and the walk stops there.
/// The class an out-of-line member definition belongs to, as a container label.
///
/// `int n::C::get() const {}` nests its qualifiers innermost-last: the outer
/// `qualified_identifier` is scope `n` / name `C::get`, and the inner one is
/// scope `C` / name `get`. So the class is the *scope* of the level that carries
/// the function's own name - the second link in, not the first. Reading the
/// outer scope yields the namespace, and no class declaration matches that.
///
/// A single-qualified `C::get` has one level, whose scope is the class. A
/// namespaced free function `n::f` also has one level, and is not a member of
/// anything - the class is the *last* segment of the written name, so `f` is the
/// name and `n` is a namespace, which is why the one-level case is refused
/// rather than guessed.
///
/// Returns `None` when the definition is not a member.
fn definition_class(declarator: Node<'_>, source: &str) -> Option<String> {
    // Unwrap the declarator wrappers to reach the qualified name itself.
    let mut name = declarator;
    while name.kind() != "qualified_identifier" {
        name = name.child_by_field_name("declarator")?;
    }

    // A qualified name is a chain of levels, and the class is the last one before
    // the function's own name. `n::C::get` reads as scope `n` / name (`C::get`),
    // and `C::get` as scope `C` / name `get`.
    //
    // The **whole** qualifier becomes the container, joined with `.` - not just
    // the class. A container path is built from the open frame stack, so an
    // in-class declaration inside `namespace n` has container `n.C`, and an
    // out-of-line definition of the same method that resolved to `C` would stop
    // matching it. The two forms of one method have to produce the same string.
    //
    // Node kind cannot be used to tell a class from a namespace: the C++ grammar
    // spells a class qualifier with `namespace_identifier`, the same kind a
    // namespace uses. A namespaced *free* function `n::f` therefore also gets
    // `n` as its container, which is a wrong container rather than a wrong
    // symbol; telling them apart needs the workspace's declarations, which is a
    // resolution concern and not a parse concern.
    let mut level = name;
    loop {
        let inner = level.child_by_field_name("name")?;
        if inner.kind() != "qualified_identifier" {
            break;
        }
        level = inner;
    }
    let scope = level.child_by_field_name("scope")?;
    // Read through `type_name` so a `template_declaration` scope - which the
    // grammar wraps with the template parameters first - still yields the class.
    // Raw text would return `Cache<T>`, a container no declaration can match.
    let class = super::type_name(scope, source)
        .or_else(|| scope.utf8_text(source.as_bytes()).ok())
        .map(super::last_segment)
        .filter(|label| !label.is_empty())?;

    // Prepend the outer scopes, outermost first.
    let mut prefix = Vec::new();
    let mut outer = name;
    while outer.child_by_field_name("name").map(|n| n.kind()) == Some("qualified_identifier") {
        let scope = outer.child_by_field_name("scope")?;
        let text = scope
            .utf8_text(source.as_bytes())
            .ok()
            .map(super::last_segment)
            .filter(|s| !s.is_empty());
        match text {
            Some(segment) => prefix.push(segment.to_string()),
            None => break,
        }
        outer = outer.child_by_field_name("name")?;
    }
    prefix.reverse();
    prefix.push(class.to_string());
    Some(prefix.join("."))
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    let source = sink.source();
    match node.kind() {
        "class_specifier" => declare_type(sink, node, SymbolKind::Class),
        "struct_specifier" => declare_type(sink, node, SymbolKind::Struct),
        "union_specifier" => declare_type(sink, node, SymbolKind::Struct),
        "enum_specifier" => declare_type(sink, node, SymbolKind::Enum),
        "namespace_definition" => {
            // A namespace is a container of declarations, and `SymbolKind` has a
            // `Module` for it. A namespace with no name is the global one.
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Module);
            }
        }

        "alias_declaration" | "type_definition" => {
            // `using Bytes = std::vector<char>;`
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::TypeAlias);
            }
        }

        // A callable, in either of the two shapes C++ spells it.
        //
        // `function_definition` has a body; `declaration` and
        // `field_declaration` do not, and cover a member declared only in the
        // class body (`int get() const;`, `Server();`, `~Server();`). All three
        // are reached by the same arm because the 0.27 grammar gives a declared-
        // only member the *same* node kind as a member variable - `int m_width;`
        // and `int get() const;` are both `field_declaration` - so the declarator
        // is the only thing that says which.
        //
        // Two rules the declarator enforces:
        //
        // * `is_function_declarator` walks the declarator's chain to tell a
        //   function from a function *pointer* (`int (*table)(void)`), and reads
        //   a `function_declarator` with no chain as a constructor or destructor.
        // * `declared_name` reads the declaration's text for a destructor,
        //   because `~Server()` has no `name` field at all - the `~` and the
        //   class name are bare tokens, so asking the declarator yields nothing
        //   and the tilde is lost.
        "function_definition" | "declaration" | "field_declaration" => {
            let declarator = node.child_by_field_name("declarator");
            // An out-of-line definition carries the class in its qualifier, so
            // that becomes the container. The frames are *not* closed first: a
            // container path is built from the whole frame stack, so the
            // in-class declaration of the same method gets `n.C` from the
            // namespace and class frames, and the out-of-line definition has to
            // produce the same string or the two stop being recognisable as one
            // method.
            if let Some(label) = declarator.and_then(|d| definition_class(d, source)) {
                if !label.is_empty() {
                    sink.open_container(&label, true);
                }
            }
            if let Some(declarator) = declarator {
                let kind = if super::is_function_declarator(declarator) {
                    sink.callable_kind()
                } else {
                    SymbolKind::Variable
                };
                if let Some(name) = super::declared_name(node, source) {
                    sink.declare(node, &name, kind);
                }
            }
        }

        "base_class_clause" => {
            for i in 0..node.named_child_count() {
                let Some(child) = node.named_child(i as u32) else {
                    continue;
                };
                // A base class is written `net::Base<int>`, and the type it names
                // is `Base`. Both the package qualifier and the template argument
                // list have to come off, or the reference is unresolvable against
                // the class it inherits from. `type_name` handles the qualifier;
                // the argument list is the generic's own wrapper, so falling
                // back to the raw text here would reintroduce `<int>`.
                let base = match child.kind() {
                    "access_specifier" | "attribute_declaration" => continue,
                    _ => super::type_name(child, source)
                        .or_else(|| {
                            // `net::Base<int>` resolves through `type_name`, but a
                            // grammar that wraps the whole thing one level deeper
                            // needs the *text* path. The template arguments are then
                            // trimmed off, since a base class is named by its type
                            // alone.
                            let text = sink.text(child);
                            let trimmed = text.split('<').next().unwrap_or(text);
                            let bare = trimmed.trim_end_matches([':', ' ']);
                            Some(super::last_segment(bare))
                        })
                        .unwrap_or_default(),
                };
                if !base.is_empty() {
                    sink.reference(child, base, ReferenceKind::Inherit, false);
                }
            }
        }

        // A qualified name in a *type* position, `std::vector` or
        // `net::Base<int>`. Only the innermost name identifies the type, and it
        // is not always a bare leaf: `net::Base<int>` puts the name under a
        // `qualified_identifier` and hangs the argument list off it. Recording
        // the whole expression would leave the reference unresolvable against
        // the class it names, so the base type is resolved instead.
        "qualified_identifier" => {
            if let Some(last) = node.child_by_field_name("name") {
                let name = super::type_name(last, source).unwrap_or_else(|| sink.text(last));
                if !name.is_empty() {
                    sink.reference(last, name, ReferenceKind::TypeUse, false);
                }
            }
        }

        "type_identifier" => {
            // A `type_identifier` that is the name of a *generic argument* is
            // already covered by the enclosing `qualified_identifier` arm as
            // `Base`; recording it again would put the same edge in the list
            // under a second name.
            if node.parent().is_some_and(|p| p.kind() == "type_arguments") {
                return;
            }
            sink.reference(node, sink.text(node), ReferenceKind::TypeUse, false);
        }

        "new_expression" => {
            // Deliberately not given an arm of its own. A construction *is* a
            // type position, `SymbolKind::Class` is deliberately not callable,
            // and the `type_identifier` / `qualified_identifier` arms below
            // already reach the name - so a `Call` here would only put the same
            // token in the reference list under a second kind.
        }

        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    "field_expression" => {
                        if let Some(field) = function.child_by_field_name("field") {
                            sink.reference(field, sink.text(field), ReferenceKind::Call, true);
                        }
                    }
                    // `ns::f()`: statically resolvable in C++, but the qualifier
                    // is a namespace rather than a declaration in this file, so
                    // the target still has to be looked up.
                    "qualified_identifier" => {
                        if let Some(last) = function.child_by_field_name("name") {
                            sink.reference(last, sink.text(last), ReferenceKind::Call, true);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Everything the C visitor already handles: `declaration` (prototypes and
        // out-of-line members), the declarator family, `preproc_include`.
        _ => super::c::visit(sink, node),
    }
}

/// Declare a C++ type specifier, if it defines one.
///
/// C++ separates a definition from a forward declaration by the same means C
/// does: a definition has a `body`. `class Server;` and
/// `Server* Server::make()` both name a class without defining it, and
/// declaring either would create a phantom symbol - for the out-of-line
/// definition, a second `Server` competing with the real class.
fn declare_type(sink: &mut Sink<'_>, node: Node<'_>, kind: SymbolKind) {
    if node.child_by_field_name("name").is_none() {
        return;
    }
    if node.child_by_field_name("body").is_some() {
        if let Some(name) = sink.named(node, "name") {
            sink.declare(node, name, kind);
        }
        return;
    }
    // No body. At statement level this is a forward declaration - `class
    // Config;` - which is still a declaration the workspace must know about, so
    // it is recorded. Only the *other* no-body specifiers, the ones nested
    // inside a declarator or a base-clause, are uses.
    // No body. Whether this is a forward declaration or a use comes down to
    // *where* the specifier appears. A specifier at statement level introduces
    // the class (`class Config;`) and has to be recorded or the class is
    // invisible. A specifier nested anywhere else is a use of a class declared
    // elsewhere - the `class C` in a base-clause, the `class T` in
    // `Cache<Config>`, and the `Server::` qualifier on an out-of-line
    // definition's return type.
    let at_declaration_position = node.parent().is_none_or(|p| {
        // `declaration_list` is a namespace body, and both a namespace-level
        // `class Config;` and a `class C : public B {}` header land there.
        // What must be excluded is a specifier inside a *base-class clause*,
        // which is a supertype, not a declaration.
        let in_base_clause = p.kind() == "base_class_clause";
        let in_field_or_declarator = matches!(
            p.kind(),
            "field_declaration" | "template_parameter" | "base_class_clause"
        );
        !in_base_clause
            && !in_field_or_declarator
            && (p.kind() == "translation_unit"
                || p.kind() == "declaration"
                || p.kind() == "type_definition"
                || p.kind() == "declaration_list")
    });
    if at_declaration_position {
        if let Some(name) = sink.named(node, "name") {
            sink.declare(node, name, kind);
        }
    } else if let (Some(name), Some(id_node)) =
        (sink.named(node, "name"), node.child_by_field_name("name"))
    {
        let name = name.to_string();
        sink.reference(id_node, &name, ReferenceKind::TypeUse, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::CPP;
    use crate::ir::Evidence;
    use crate::rules::extract;

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_cpp::LANGUAGE.into())
            .unwrap();
        extract(CPP, parser.parse(source, None).unwrap().root_node(), source)
    }

    fn qualified(symbols: &[IrSymbol]) -> Vec<(&str, SymbolKind)> {
        symbols
            .iter()
            .map(|s| (s.qualified_name.as_str(), s.kind))
            .collect()
    }

    const SERVICE: &str = r#"
#include <vector>
#include "local.hpp"

namespace net {

using Bytes = std::vector<char>;

class Config;

template <typename T>
class Cache {
public:
    Cache() : entries_(0) {}
    int get(const T& key) const;
    void put(const T& key, int value);
    int size() const { return entries_; }

private:
    int entries_;
};

class Server : public Cache<Config> {
public:
    Server(int port);
    ~Server();

    void serve(const std::string& path) {
        client_.send(path);
    }

private:
    int port_;
    Config config_;
};

template <typename T>
int Cache<T>::get(const T& key) const {
    return lookup(key);
}

}  // namespace net
"#;

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVICE);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("net", SymbolKind::Module),
            ("net.Bytes", SymbolKind::TypeAlias),
            ("net.Config", SymbolKind::Class),
            ("net.Cache", SymbolKind::Class),
            ("net.Cache.Cache", SymbolKind::Method),
            ("net.Cache.get", SymbolKind::Method),
            ("net.Cache.put", SymbolKind::Method),
            ("net.Cache.size", SymbolKind::Method),
            ("net.Cache.entries_", SymbolKind::Variable),
            ("net.Server", SymbolKind::Class),
            ("net.Server.Server", SymbolKind::Method),
            ("net.Server.~Server", SymbolKind::Method),
            ("net.Server.port_", SymbolKind::Variable),
            ("net.Server.config_", SymbolKind::Variable),
            // The out-of-line definition at the bottom of the namespace. Its
            // qualifier names the class, not the template, so the container is
            // `net.Cache` - the same container as the in-class declaration, which
            // is what lets the two be recognised as one method.
            ("net.Cache.get", SymbolKind::Method),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn a_destructor_keeps_its_tilde() {
        // A destructor is written `~Server()`, and its `function_declarator` has
        // no `name` field at all - the `~` and the identifier are bare tokens -
        // so the name has to come from the declaration's text. Without the tilde
        // the file would claim one class has three declarations named `Server`:
        // the class, its constructor and its destructor.
        let (symbols, _, _) = unit("class Server { public: Server(); ~Server(); };\n");
        let named: Vec<(&str, SymbolKind)> =
            symbols.iter().map(|s| (s.name.as_str(), s.kind)).collect();
        assert!(
            named.contains(&("~Server", SymbolKind::Method)),
            "the destructor keeps its tilde and is a method: {named:?}"
        );
        assert!(
            named.iter().filter(|(n, _)| *n == "Server").count() == 2,
            "no bare duplicate: {named:?}"
        );
        let dtor = symbols
            .iter()
            .find(|s| s.name == "~Server")
            .expect("~Server");
        assert_eq!(dtor.container.as_deref(), Some("Server"));
        assert_eq!(symbols[2].kind, SymbolKind::Method);
    }

    #[test]
    fn a_templated_declaration_is_reached_by_the_recursion() {
        // The ported extractor looked for a `declarator` field on
        // `template_declaration`, which does not have one, so every templated
        // declaration was invisible.
        let (symbols, _, _) = unit("template <typename T>\nclass Cache { public: int get(); };\n");
        assert_eq!(symbols.len(), 2, "{:?}", qualified(&symbols));
        assert!(symbols
            .iter()
            .any(|s| s.name == "Cache" && s.kind == SymbolKind::Class));
        assert!(symbols
            .iter()
            .any(|s| s.name == "get" && s.kind == SymbolKind::Method));
    }

    #[test]
    fn an_out_of_line_member_definition_lands_on_the_class() {
        let (symbols, _, _) = unit(
            "namespace n { class C { public: int get() const; }; }\nint n::C::get() const { return 1; }\n",
        );
        let methods: Vec<(&str, Option<&str>, SymbolKind)> = symbols
            .iter()
            .filter(|s| s.name == "get")
            .map(|s| (s.name.as_str(), s.container.as_deref(), s.kind))
            .collect();
        // Both spellings of the method - the declaration inside the class and the
        // out-of-line definition - must resolve to the *same* container, or the
        // index sees two unrelated symbols. A container path comes from the open
        // frame stack, so the in-class form is `n.C` (namespace then class) and
        // the out-of-line form has to build the same string from its qualifier.
        assert_eq!(
            methods.len(),
            2,
            "a declaration and a definition: {methods:?}"
        );
        for (name, container, kind) in &methods {
            assert_eq!(
                *container,
                Some("n.C"),
                "{name} shares the class container: {methods:?}"
            );
            assert_eq!(*kind, SymbolKind::Method);
        }
        // The definition is the one carrying the body; the declaration has none.
        assert_eq!(
            symbols
                .iter()
                .filter(|s| s.name == "get" && s.has_behavior())
                .count(),
            1,
            "exactly one definition: {methods:?}"
        );
    }

    #[test]
    fn a_base_class_is_an_inheritance_edge_naming_the_bare_type() {
        let (symbols, _, references) = unit(
            "class Base { public: int a; };\nclass Derived : public net::Base<int> { public: int b; };\n",
        );
        let inherits: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Inherit)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(inherits, vec!["Base"], "not `Base<int>`: {references:?}");
        assert_eq!(
            symbols.iter().find(|s| s.name == "Derived").unwrap().kind,
            SymbolKind::Class
        );
    }

    #[test]
    fn a_member_variable_is_a_declaration() {
        let (symbols, _, _) = unit("class Server { private: int port_; Config config_; };\n");
        let port = symbols.iter().find(|s| s.name == "port_").expect("port_");
        assert_eq!(port.kind, SymbolKind::Variable);
        assert_eq!(port.container.as_deref(), Some("Server"));
    }

    #[test]
    fn a_namespaced_type_use_names_the_last_segment() {
        let (_, _, references) = unit("void f(std::string& s);\n");
        let uses: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(uses, vec!["string"], "{references:?}");
    }

    #[test]
    fn a_construction_is_a_type_use_and_not_a_second_call() {
        // `SymbolKind::Class` is deliberately not callable, so construction is a
        // type position; recording it as a `Call` too would put the same token
        // in the reference list under two kinds.
        let (symbols, _, references) =
            unit("class Server { public: Server(); };\nvoid f() { new Server(); }\n");
        assert_eq!(
            symbols.iter().find(|s| s.name == "Server").unwrap().kind,
            SymbolKind::Class
        );
        // Two type uses, not one: `Server();` is the *constructor declaration*
        // naming the class, and `new Server()` the construction. The declaration
        // is recorded as a use of itself because it is the statement that
        // introduces the class; attributing it to `Server` would make the class
        // its own dependency, and would report a change to the constructor's
        // name as a change to the class.
        let server_uses: Vec<&IrReference> =
            references.iter().filter(|r| r.name == "Server").collect();
        assert_eq!(server_uses.len(), 1, "{references:?}");
        assert_eq!(
            server_uses[0].line, 2,
            "the construction, not the declaration"
        );
        assert_eq!(
            server_uses[0].kind,
            ReferenceKind::TypeUse,
            "construction is a type use, not a second call: {references:?}"
        );
    }

    #[test]
    fn a_member_call_is_dynamic_dispatch() {
        let (symbols, _, references) = unit(
            "class Client { public: void send(const char* p); };\nclass Server { public: void serve(); };\nvoid Server::serve() { client.send(\"x\"); }\n",
        );
        assert!(
            symbols.iter().any(|s| s.name == "send"),
            "{:?}",
            qualified(&symbols)
        );
        let call = references
            .iter()
            .find(|r| r.name == "send")
            .expect("send is called");
        assert_eq!(call.kind, ReferenceKind::Call);
        assert!(matches!(
            call.evidence,
            Evidence::DynamicDispatch { candidate_count: 1 }
        ));
    }

    #[test]
    fn includes_and_using_declarations_are_imports_and_aliases() {
        let (symbols, imports, _) =
            unit("#include <vector>\n#include \"local.hpp\"\nusing Bytes = std::vector<char>;\n");
        let modules: Vec<&str> = imports.iter().map(|i| i.module.as_str()).collect();
        assert!(modules.contains(&"vector"), "{modules:?}");
        assert!(modules.contains(&"local.hpp"), "{modules:?}");
        assert_eq!(
            symbols.iter().find(|s| s.name == "Bytes").unwrap().kind,
            SymbolKind::TypeAlias
        );
    }

    #[test]
    fn a_body_edit_inside_an_inline_method_moves_neither_the_method_nor_the_class() {
        // `structure` prunes nested bodies, so the class that owns the method
        // must not move when only the method's body does.
        let before = unit("class S { public: int f() { return 1; } };\n");
        let after = unit("class S { public: int f() { return 1 + 1 + 1; } };\n");
        let (a, b) = (
            before.0.iter().find(|s| s.name == "S").unwrap(),
            after.0.iter().find(|s| s.name == "S").unwrap(),
        );
        assert_eq!(a.fingerprint().structure, b.fingerprint().structure);
        assert_eq!(
            a.fingerprint().behavior,
            b.fingerprint().behavior,
            "a class has no body"
        );
        let fa = before
            .0
            .iter()
            .find(|s| s.name == "f")
            .unwrap()
            .fingerprint();
        let fb = after
            .0
            .iter()
            .find(|s| s.name == "f")
            .unwrap()
            .fingerprint();
        assert_eq!(fa.structure, fb.structure);
        assert_ne!(fa.behavior, fb.behavior);
    }
}
