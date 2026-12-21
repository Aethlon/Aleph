//! Generic extraction for grammars whose node kinds share the common
//! declaration / call / import shapes.
//!
//! Java, C#, Ruby, PHP, Bash and Lua do not each need a bespoke walker to be
//! useful in the graph. Their function/class declarations carry a `name` field,
//! their calls expose a callee through `function`/`name`/`method`, and their
//! imports are a directive plus a dotted path. This module reads those shapes
//! and leaves the language-specific refinements to a dedicated walker when one
//! is added.
//!
//! It is deliberately conservative: a declaration it cannot name is skipped
//! rather than emitted as `""`, and a call whose callee it cannot identify
//! produces no reference. A missing edge is recoverable; a fabricated one is
//! not.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    let kind = node.kind();
    match kind {
        "function_definition"
        | "function_declaration"
        | "method_declaration"
        | "method_definition"
        | "function_item"
        | "function"
        | "def"
        | "singleton_method"
        | "constructor_declaration"
        | "local_function_statement"
        | "procedure_declaration"
        | "function_signature"
        | "let_binding"
        | "type_binding" => {
            if let Some(name) = declaration_name(sink, node) {
                sink.declare(node, &name, sink.callable_kind());
            }
        }

        "class_declaration"
        | "class_definition"
        | "class"
        | "interface_declaration"
        | "trait_declaration"
        | "struct_declaration"
        | "record_declaration"
        | "object_declaration"
        | "enum_declaration"
        | "module_declaration"
        | "module_definition"
        | "namespace_declaration"
        | "struct_definition" => {
            if let Some(name) = declaration_name(sink, node) {
                let symbol_kind = match kind {
                    "interface_declaration" => SymbolKind::Interface,
                    "trait_declaration" => SymbolKind::Trait,
                    "struct_declaration" => SymbolKind::Struct,
                    "enum_declaration" => SymbolKind::Enum,
                    _ => SymbolKind::Class,
                };
                sink.declare(node, &name, symbol_kind);
            }
        }

        "call_expression"
        | "method_invocation"
        | "invocation_expression"
        | "call"
        | "function_call"
        | "command" => {
            if let Some((name, dynamic)) = call_target(sink, node) {
                sink.reference(node, &name, ReferenceKind::Call, dynamic);
            }
        }

        "binary_operator" => {
            // R's `greet <- function(n) ...`: the declaration is an assignment
            // whose right side is a function literal, not a function node with a
            // name field.
            let operator = node
                .child_by_field_name("operator")
                .map(|operator| sink.text(operator).trim().to_string())
                .unwrap_or_default();
            if matches!(operator.as_str(), "<-" | "<<-" | "=") {
                if let (Some(lhs), Some(rhs)) = (
                    node.child_by_field_name("lhs"),
                    node.child_by_field_name("rhs"),
                ) {
                    if rhs.kind() == "function_definition" {
                        let name = sink.text(lhs).trim();
                        if !name.is_empty() {
                            sink.declare(node, name, SymbolKind::Function);
                        }
                    }
                }
            }
        }

        "import_declaration"
        | "using_directive"
        | "namespace_use_declaration"
        | "import_statement"
        | "import_header" => {
            if let Some((module, name)) = import_target(sink, node) {
                sink.import(node, &module, &name);
            }
        }

        _ => {}
    }
}

/// The declaration's name: a `name` field when the grammar has one, otherwise
/// the first identifier-like child (C-style declarators).
fn declaration_name(sink: &Sink<'_>, node: Node<'_>) -> Option<String> {
    for field in ["name", "pattern", "declarator"] {
        if let Some(name) = node.child_by_field_name(field) {
            let text = sink.text(name).trim();
            // R's function literal names itself "function"; it is not a name,
            // and falling through would name the declaration after a parameter.
            if text == "function" {
                return None;
            }
            if !text.is_empty() {
                return Some(first_token(text));
            }
        }
    }
    first_identifier_deep(sink, node, 0)
}

fn is_primitive_type(text: &str) -> bool {
    matches!(
        text,
        "String"
            | "Int"
            | "Integer"
            | "Long"
            | "Double"
            | "Float"
            | "Bool"
            | "Boolean"
            | "Void"
            | "Any"
            | "Char"
            | "Short"
            | "Byte"
    )
}

fn first_token(text: &str) -> String {
    text.split_whitespace()
        .next()
        .unwrap_or(text)
        .split('(')
        .next()
        .unwrap_or(text)
        .trim()
        .to_string()
}

fn first_identifier_deep(sink: &Sink<'_>, node: Node<'_>, depth: usize) -> Option<String> {
    if depth > 3 {
        return None;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if matches!(
            child.kind(),
            "identifier" | "type_identifier" | "constant" | "field_identifier" | "simple_symbol"
        ) {
            let text = sink.text(child).trim();
            if !text.is_empty() && !is_primitive_type(text) {
                return Some(first_token(text));
            }
        }
        if let Some(found) = first_identifier_deep(sink, child, depth + 1) {
            return Some(found);
        }
    }
    None
}

/// The callee of a call-like node, and whether it is a receiver-based dispatch.
fn call_target(sink: &Sink<'_>, node: Node<'_>) -> Option<(String, bool)> {
    let callee = node
        .child_by_field_name("function")
        .or_else(|| node.child_by_field_name("command_name"))
        .or_else(|| node.child_by_field_name("method"))
        .or_else(|| node.child_by_field_name("name"))
        .or_else(|| node.named_child(0))?;

    // `obj.method()` / `Type::method()`: take the member, and treat anything
    // with an explicit receiver as dynamic unless it is `this`/`self`/`super`.
    let member = callee
        .child_by_field_name("name")
        .or_else(|| callee.child_by_field_name("property"))
        .or_else(|| callee.child_by_field_name("field"))
        .unwrap_or(callee);

    let raw = sink.text(member).trim();
    if raw.is_empty() {
        return None;
    }
    let name = raw
        .rsplit("::")
        .next()
        .unwrap_or(raw)
        .rsplit('.')
        .next()
        .unwrap_or(raw)
        .trim()
        .to_string();
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }

    let receiver = callee
        .child_by_field_name("object")
        .or_else(|| callee.child_by_field_name("expression"))
        .or_else(|| node.child_by_field_name("receiver"))
        .map(|receiver| sink.text(receiver).trim());
    let dynamic = match receiver {
        Some(receiver) => !matches!(receiver, "this" | "self" | "super" | "base" | "$this"),
        None => false,
    };
    Some((name, dynamic))
}

/// Strip an import directive down to its module and bound name.
fn import_target(sink: &Sink<'_>, node: Node<'_>) -> Option<(String, String)> {
    let raw = sink
        .text(node)
        .replace(|c| matches!(c, ';' | '{' | '}' | '*'), " ");
    let mut tokens: Vec<&str> = raw
        .split_whitespace()
        .filter(|token| {
            !matches!(
                *token,
                "import" | "static" | "using" | "from" | "require" | "include" | "as" | "#include"
            )
        })
        .collect();
    let module = tokens
        .pop()?
        .trim_matches(|c| c == '"' || c == '\'' || c == ',');
    if module.is_empty() {
        return None;
    }
    let name = module
        .rsplit(['.', ':', '/', '\\'])
        .next()
        .unwrap_or(module)
        .to_string();
    Some((module.to_string(), name))
}
