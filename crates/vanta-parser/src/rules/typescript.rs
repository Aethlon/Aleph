//! TypeScript and JavaScript extraction.
//!
//! Ported from the tree-sitter extractor in `apps/desktop/src-tauri/src/indexer/ts_parser.rs`,
//! whose import parsing is kept essentially verbatim - it reads the named
//! bindings out of the statement text, which for a syntactically simple import
//! is the same thing the tree says. Three deliberate changes:
//!
//! * **Arrow functions are normalised to `SymbolKind::Function`.** The ported
//!   extractor invented a `hook` / `component` / `function` distinction from the
//!   *spelling* of a variable's name - `use` prefix, capital first letter.
//!   `vanta-core`'s `SymbolKind` has no such variants, and the spelling of a
//!   binding is not a property of the language: renaming `useThing` to
//!   `loadThing` must not change what it is.
//! * **Re-exports are imports.** `export { x } from "./y"` declares the same
//!   dependency edge as `import { x } from "./y"`, and the ported extractor only
//!   saw the first.
//! * **Methods are methods.** `method_definition` inside a `class_declaration`
//!   resolves to `SymbolKind::Method` through the same container rule as every
//!   other language, rather than being a separate kind string.
//!
//! `.js` files arrive here too: the TSX grammar is a superset of both dialects
//! and is the single grammar the extractors are verified against. The dialect is
//! recorded separately, so a consumer can still tell the two apart.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, type_name, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

/// Extract every declaration, import and reference from a TypeScript or
/// JavaScript file.
pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    match node.kind() {
        "function_declaration" | "generator_function_declaration" => {
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, sink.callable_kind());
            }
        }
        // A declaration with no body - an overload signature or an ambient
        // declaration. Still callable, still a symbol, and it carries no
        // behaviour fingerprint because there is nothing to fingerprint.
        "function_signature" => {
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, sink.callable_kind());
            }
        }
        "method_definition" => {
            // Always a method, whatever encloses it: the grammar only produces
            // this node inside a class or an object literal's type.
            if let Some(name) = sink.named(node, "name") {
                sink.declare(node, name, SymbolKind::Method);
            }
        }
        "class_declaration" | "abstract_class_declaration" => {
            declare_named(sink, node, SymbolKind::Class);
        }
        "interface_declaration" => declare_named(sink, node, SymbolKind::Interface),
        "enum_declaration" => declare_named(sink, node, SymbolKind::Enum),
        "type_alias_declaration" => declare_named(sink, node, SymbolKind::TypeAlias),
        "module" | "internal_module" => declare_named(sink, node, SymbolKind::Module),

        // `const handler = (req) => ...`: a function whose name is a binding,
        // not a `function` keyword. This is the ported extractor's
        // `variable_declaration` arm, reached through the declarator so the name
        // is the binding rather than the first child.
        //
        // Declared on the *arrow function*, not on the declarator: the arrow is
        // where the `body` field is, and taking the interface from the declarator
        // would swallow the body into the signature - which is the one thing the
        // `interface` level exists to avoid.
        "variable_declarator" => {
            let Some(value) = node.child_by_field_name("value") else {
                return;
            };
            // A destructuring pattern binds names; it does not name a callable.
            let named = node
                .child_by_field_name("name")
                .is_some_and(|n| n.kind() == "identifier");
            if !named {
                return;
            }

            if matches!(value.kind(), "arrow_function" | "function_expression") {
                // `const handler = (req) => ...`: declared on the arrow, not the
                // declarator, so the body is the behaviour fingerprint.
                if let Some(name) = sink.named(node, "name") {
                    sink.declare(value, name, sink.callable_kind());
                }
                return;
            }

            // `const adoptBytes = useCallback((...) => ..., [deps])`: the
            // declarator names a callable whose body is the first argument.
            // Without this, nested hook callbacks are invisible to the graph,
            // which makes a whole class of editor code look like it has no
            // local functions. Only hook-shaped calls are accepted; a generic
            // `const x = wrap(fn)` must not invent a declaration.
            if value.kind() == "call_expression" {
                let callee = value
                    .child_by_field_name("function")
                    .map(|node| sink.text(node).to_ascii_lowercase())
                    .unwrap_or_default();
                let hook = callee
                    .rsplit(|character| character == '.' || character == ':')
                    .next()
                    .unwrap_or(callee.as_str())
                    .starts_with("use");
                if !hook {
                    return;
                }
                let Some(argument) = value
                    .child_by_field_name("arguments")
                    .and_then(|arguments| arguments.named_child(0))
                else {
                    return;
                };
                if matches!(argument.kind(), "arrow_function" | "function_expression") {
                    if let Some(name) = sink.named(node, "name") {
                        sink.declare(argument, name, sink.callable_kind());
                    }
                }
            }
        }

        // Parsed from the tree, not the statement text. Splitting the source on
        // `,` and ` from ` cannot see an alias - `import { writeFile as write }`
        // binds `write`, and a text walk records `writeFile`, so the index would
        // resolve a reference the file never names and miss the one it does.
        "import_statement" => {
            let Some(raw) = sink.named(node, "source") else {
                return;
            };
            let module = raw.trim_matches(|c| c == '\'' || c == '"' || c == '`');
            let mut bound = false;

            for i in 0..node.child_count() {
                let Some(clause) = node.child(i) else {
                    continue;
                };
                if clause.kind() != "import_clause" {
                    continue;
                }
                for j in 0..clause.child_count() {
                    let Some(part) = clause.child(j) else {
                        continue;
                    };
                    match part.kind() {
                        // A default import: the clause *is* the name.
                        "identifier" | "type_identifier" => {
                            let name = sink.text(part);
                            if !name.is_empty() {
                                sink.import(node, module, name);
                                bound = true;
                            }
                        }
                        // `import * as ns from "m"` binds the namespace alias.
                        "namespace_import" => {
                            if let Some(alias) = part.named_child(0) {
                                let name = sink.text(alias);
                                if !name.is_empty() {
                                    sink.import(node, module, name);
                                    bound = true;
                                }
                            }
                        }
                        "named_imports" => {
                            for k in 0..part.child_count() {
                                let Some(spec) = part.child(k) else { continue };
                                if spec.kind() != "import_specifier" {
                                    continue;
                                }
                                // The alias is what the file calls it; without
                                // one, the imported name is the binding.
                                let name = spec
                                    .child_by_field_name("alias")
                                    .or_else(|| spec.child_by_field_name("name"))
                                    .map_or("", |n| sink.text(n));
                                if !name.is_empty() {
                                    sink.import(node, module, name);
                                    bound = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            // `import "./styles.css"` is a side-effect import: a dependency on the
            // module with no binding at all, which is distinct from importing a
            // symbol that happens to share the module's name.
            if !bound {
                sink.import(node, module, "");
            }
        }

        "export_statement" => {
            // `export ... from "./y"` re-exports whatever `./y` exports, so the
            // module edge exists whether or not a local name was introduced.
            if let Some(raw) = sink.named(node, "source") {
                let module = raw.trim_matches(|c| c == '\'' || c == '"' || c == '`');
                let statement = sink.text(node);
                let before_from = statement.split(" from ").next().unwrap_or(statement);
                let mut bound = false;
                if let Some(open) = before_from.find('{') {
                    if let Some(close) = before_from[open + 1..].find('}') {
                        for binding in before_from[open + 1..open + 1 + close].split(',') {
                            let exported = binding.split_whitespace().next().unwrap_or("");
                            if !exported.is_empty() {
                                sink.import(node, module, exported);
                                bound = true;
                            }
                        }
                    }
                }
                if !bound {
                    sink.import(node, module, super::last_segment(module));
                }
            }
        }

        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                match function.kind() {
                    "identifier" => {
                        sink.reference(function, sink.text(function), ReferenceKind::Call, false)
                    }
                    "member_expression" => {
                        // A computed property (`o[k]`) has no method name: the
                        // target is decided at run time and the subscript is a
                        // key, not a method. Naming it would invent a
                        // declaration that does not exist, so nothing is
                        // recorded - which is strictly better than recording a
                        // wrong name at `DynamicDispatch` confidence.
                        if let Some(property) = function.child_by_field_name("property") {
                            if property.kind() == "property_identifier" {
                                sink.reference(
                                    property,
                                    sink.text(property),
                                    ReferenceKind::Call,
                                    true,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        "new_expression" => {
            // `new Server()` constructs rather than calls, but it binds to the
            // same declaration and `SymbolKind::Class` is not callable, so it is
            // a `Call` and not a `TypeUse`.
            if let Some(constructor) = node.child_by_field_name("constructor") {
                match constructor.kind() {
                    "identifier" => sink.reference(
                        constructor,
                        sink.text(constructor),
                        ReferenceKind::Call,
                        false,
                    ),
                    "member_expression" => {
                        if let Some(property) = constructor.child_by_field_name("property") {
                            if property.kind() == "property_identifier" {
                                sink.reference(
                                    property,
                                    sink.text(property),
                                    ReferenceKind::Call,
                                    true,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        "type_identifier" => {
            sink.reference(node, sink.text(node), ReferenceKind::TypeUse, false);
        }

        "nested_type_identifier" => {
            if let Some(last) = node.child_by_field_name("name") {
                sink.reference(last, sink.text(last), ReferenceKind::TypeUse, false);
            }
        }

        "generic_type" => {
            if let Some(name) = node.child_by_field_name("name") {
                match name.kind() {
                    "identifier" => {
                        sink.reference(name, sink.text(name), ReferenceKind::TypeUse, false)
                    }
                    "nested_type_identifier" => {
                        if let Some(last) = name.child_by_field_name("name") {
                            sink.reference(last, sink.text(last), ReferenceKind::TypeUse, false);
                        }
                    }
                    _ => {}
                }
            }
        }

        "extends_clause" | "extends_type_clause" | "implements_clause" => {
            // `class A extends B`, `interface A extends B` and
            // `class A implements B` are all inheritance edges, which is not the
            // same relationship as using `B` as a type.
            let source = sink.source();
            let child = match node.kind() {
                "extends_clause" => node.child_by_field_name("value"),
                _ => node.named_child(0),
            };
            if let Some(child) = child {
                let name = type_name(child, source)
                    .or_else(|| match child.kind() {
                        "type_identifier" | "identifier" => Some(sink.text(child)),
                        _ => None,
                    })
                    .unwrap_or("");
                if !name.is_empty() {
                    sink.reference(child, name, ReferenceKind::Inherit, false);
                }
            }
        }

        "decorator" => {
            // `@Injectable()` and `@Component`: the decorator's own name.
            if let Some(inner) = node.named_child(0) {
                let name = match inner.kind() {
                    "call_expression" => inner
                        .child_by_field_name("function")
                        .map(|f| sink.text(f))
                        .unwrap_or(""),
                    "member_expression" => inner
                        .child_by_field_name("property")
                        .map(|p| sink.text(p))
                        .unwrap_or(""),
                    _ => sink.text(inner),
                };
                if !name.is_empty() {
                    sink.reference(inner, name, ReferenceKind::Decorator, false);
                }
            }
        }

        "identifier" => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::TYPESCRIPT;
    use crate::ir::Evidence;
    use crate::rules::extract;

    fn unit(source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        extract(
            TYPESCRIPT,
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
import { readFile, writeFile as write } from 'node:fs/promises';
import Config from './config';
import * as helpers from './helpers';
import './styles.css';
export { helper } from './helper';

export interface Options {
  retries: number;
}

export enum Mode { Fast, Slow }

export type Handler = (req: string) => string;

@Component({ selector: 'app' })
export class Server<T> extends BaseServer<T> implements Options {
  private options: Options = { retries: 3 };

  constructor(private client: Client) {}

  async serve(path: string): Promise<string> {
    const body = await readFile(path);
    return helpers.trim(body);
  }

  static build(): Server<Config> { return new Server(new Client()); }
}

export const useThing = (input: string) => input.trim();
export const Widget = (props: Props) => null;

export function serveDirect(path: string): number {
  return lookup(path);
}
";

    #[test]
    fn every_declaration_kind_is_normalised() {
        let (symbols, _, _) = unit(SERVICE);
        let found = qualified(&symbols);
        for (name, kind) in [
            ("Options", SymbolKind::Interface),
            ("Mode", SymbolKind::Enum),
            ("Handler", SymbolKind::TypeAlias),
            ("Server", SymbolKind::Class),
            ("Server.constructor", SymbolKind::Method),
            ("Server.serve", SymbolKind::Method),
            ("Server.build", SymbolKind::Method),
            // The ported extractor called these `hook` and `component` from the
            // spelling of the binding. They are functions.
            ("useThing", SymbolKind::Function),
            ("Widget", SymbolKind::Function),
            ("serveDirect", SymbolKind::Function),
        ] {
            assert!(
                found.contains(&(name, kind)),
                "missing {name} as {}; got {found:?}",
                kind.as_str()
            );
        }
    }

    #[test]
    fn an_arrow_function_bound_to_a_name_is_a_function_not_a_component() {
        // The judgement call, stated: `use`/`Component` naming is a convention,
        // and a rename must not change what a declaration is.
        let (symbols, _, _) =
            unit("export const useThing = () => 1;\nexport const Other = () => 2;\n");
        assert_eq!(symbols[0].kind, SymbolKind::Function);
        assert_eq!(symbols[1].kind, SymbolKind::Function);
    }

    #[test]
    fn a_non_arrow_binding_is_not_a_declaration() {
        let (symbols, _, _) = unit("const LIMIT = 10;\nexport function f() { return LIMIT; }\n");
        let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["f"], "a constant is not a callable: {names:?}");
    }

    #[test]
    fn imports_name_the_module_and_the_binding() {
        let (_, imports, _) = unit(SERVICE);
        let bindings: Vec<(&str, &str)> = imports
            .iter()
            .map(|i| (i.module.as_str(), i.name.as_str()))
            .collect();
        assert!(
            bindings.contains(&("node:fs/promises", "readFile")),
            "{bindings:?}"
        );
        assert!(
            bindings.contains(&("node:fs/promises", "write")),
            "an alias binds the local name, not the imported one: {bindings:?}"
        );
        assert!(bindings.contains(&("./config", "Config")), "{bindings:?}");
        // `import * as helpers` is a namespace binding, so the name is
        // `helpers` - the alias - and not the last path segment.
        assert!(bindings.contains(&("./helpers", "helpers")), "{bindings:?}");
        // A side-effect import has no binding at all, so the name stays empty.
        assert!(
            bindings
                .iter()
                .any(|(module, name)| *module == "./styles.css" && name.is_empty()),
            "a bare import binds nothing: {bindings:?}"
        );
        assert!(
            bindings.contains(&("./helper", "helper")),
            "a re-export is a dependency edge too: {bindings:?}"
        );
    }

    #[test]
    fn a_type_annotation_is_a_type_use_and_a_call_is_a_call() {
        let (_, _, references) =
            unit("export class Config {}\nexport function load(c: Config): Config { return c; }\n");
        // A declaration node has no impact confidence of its own; what must clear the
        // floor is the reference to it.

        let type_uses: Vec<&IrReference> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::TypeUse && r.name == "Config")
            .collect();
        // One edge, not two: the parameter and the return type are two
        // occurrences of the same relationship, and a reference list is a set.
        assert_eq!(
            type_uses.len(),
            1,
            "both mentions are one edge: {references:?}"
        );
        assert!(type_uses[0].evidence.base_confidence() >= 0.95);

        // The interface says `Options`; the class extends and implements. All
        // three are inheritance, not plain type use.
        let (symbols, _, references) =
            unit("interface A {}\ninterface B {}\nclass C extends A implements B {}\n");
        let inherits: Vec<&str> = references
            .iter()
            .filter(|r| r.kind == ReferenceKind::Inherit)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(inherits.len(), 2, "{references:?}");
        assert!(
            inherits.contains(&"A") && inherits.contains(&"B"),
            "{inherits:?}"
        );
        assert_eq!(
            symbols.iter().find(|s| s.name == "C").unwrap().kind,
            SymbolKind::Class
        );
    }

    #[test]
    fn a_member_call_is_dynamic_and_a_bare_call_is_resolved() {
        let (symbols, _, references) =
            unit("export function fetch2() {}\nfunction f(c: Client) { c.fetch2(); }\n");
        assert_eq!(
            symbols.iter().find(|s| s.name == "fetch2").unwrap().kind,
            SymbolKind::Function
        );
        let call = references
            .iter()
            .find(|r| r.name == "fetch2")
            .expect("fetch2 is called");
        assert_eq!(call.kind, ReferenceKind::Call);
        assert!(matches!(
            call.evidence,
            Evidence::DynamicDispatch { candidate_count: 1 }
        ));
        assert!(
            !call.drives_impact(vanta_core::DEFAULT_CONFIDENCE_FLOOR),
            "a dynamic site is recorded but never drives propagation"
        );

        let (_, _, references) = unit("export function lookup() {}\nfunction f() { lookup(); }\n");
        let bare = references
            .iter()
            .find(|r| r.name == "lookup")
            .expect("lookup is called");
        assert!(matches!(bare.evidence, Evidence::ResolvedSymbol { .. }));
        assert_eq!(bare.confidence(), 1.0);
    }

    #[test]
    fn a_computed_member_call_invents_no_method_name() {
        // `o[k]()` targets a method chosen at run time. The honest output is no
        // name at all - recording `k` would be a wrong declaration at dynamic
        // confidence, which is worse than nothing.
        let (_, _, references) = unit("function f(o: any, k: string) { o[k](); }\n");
        assert!(
            !references.iter().any(|r| r.kind == ReferenceKind::Call),
            "a computed call has no nameable target: {references:?}"
        );
    }

    #[test]
    fn a_constructor_call_binds_to_the_class() {
        let (symbols, _, references) =
            unit("export class Client {}\nexport function build() { return new Client(); }\n");
        assert_eq!(
            symbols.iter().find(|s| s.name == "Client").unwrap().kind,
            SymbolKind::Class
        );
        let ctor = references
            .iter()
            .find(|r| r.name == "Client")
            .expect("Client is constructed");
        assert_eq!(
            ctor.kind,
            ReferenceKind::Call,
            "construction is not a type use"
        );
        assert!(matches!(ctor.evidence, Evidence::ResolvedSymbol { .. }));
    }

    #[test]
    fn a_decorator_is_recorded_as_such() {
        let (_, _, references) = unit("@Component({ selector: 'app' })\nexport class Server {}\n");
        let decorator = references
            .iter()
            .find(|r| r.kind == ReferenceKind::Decorator)
            .expect("the decorator is recorded");
        assert_eq!(decorator.name, "Component");
    }

    #[test]
    fn a_signature_without_a_body_has_no_behaviour_fingerprint() {
        let (symbols, _, _) = unit("export interface A { f(x: string): void; }\n");
        let a = symbols.iter().find(|s| s.name == "A").unwrap();
        assert_eq!(
            a.fingerprint().behavior,
            0,
            "an interface declares no behaviour"
        );
    }

    #[test]
    fn a_generic_class_names_itself_and_not_its_argument() {
        let (symbols, _, _) = unit("class Base<T> {}\nexport class Server<T> extends Base<T> {}\n");
        let server = symbols.iter().find(|s| s.name == "Server").unwrap();
        assert_eq!(
            server.container, None,
            "a generic parameter is not a container"
        );
    }

    #[test]
    fn a_method_is_inside_its_class_and_the_class_is_not_its_own_container() {
        let (symbols, _, _) =
            unit("export class Server { async serve(p: string) { return p; } }\n");
        let serve = symbols.iter().find(|s| s.name == "serve").unwrap();
        assert_eq!(serve.kind, SymbolKind::Method);
        assert_eq!(serve.container.as_deref(), Some("Server"));
        assert_eq!(serve.depth(), 1);
    }

    #[test]
    fn a_hook_callback_is_a_nested_function() {
        let (symbols, _, _) = unit(
            "export function useThing() {\n  const adopt = useCallback(() => 1, []);\n  return adopt;\n}\n",
        );
        let adopt = symbols
            .iter()
            .find(|symbol| symbol.name == "adopt")
            .expect("the useCallback body is a symbol");
        assert_eq!(adopt.kind, SymbolKind::Function);
        assert_eq!(adopt.container.as_deref(), Some("useThing"));
        assert_eq!(adopt.qualified_name, "useThing.adopt");
    }
}
