//! Elixir extraction.
//!
//! Elixir has no declaration keywords at the grammar level: `def`, `defp` and
//! `defmodule` are ordinary calls whose target happens to be a macro. A generic
//! walker therefore reads them as calls and misses every declaration. This
//! module recognises the declaration macros before falling back to call edges.

use tree_sitter::Node;
use vanta_core::SymbolKind;

use super::{run, Sink};
use crate::ir::{IrImport, IrReference, IrSymbol, ReferenceKind};

pub fn extract(root: Node<'_>, source: &str) -> (Vec<IrSymbol>, Vec<IrImport>, Vec<IrReference>) {
    run(source, root, visit)
}

fn visit(sink: &mut Sink<'_>, node: Node<'_>) {
    if node.kind() != "call" {
        return;
    }
    let Some(target) = node.child_by_field_name("target") else {
        return;
    };
    let name = sink.text(target).trim();
    match name {
        "def" | "defp" | "defmacro" | "defguard" | "defguardp" => {
            if let Some(declared) = first_argument(sink, node) {
                sink.declare(node, &declared, sink.callable_kind());
            }
        }
        "defmodule" | "defprotocol" | "defimpl" => {
            if let Some(declared) = first_argument(sink, node) {
                sink.declare(node, &declared, SymbolKind::Class);
            }
        }
        "alias" | "import" | "use" | "require" => {
            if let Some(module) = first_argument(sink, node) {
                let bound = module.rsplit('.').next().unwrap_or(&module).to_string();
                sink.import(node, &module, &bound);
            }
        }
        _ => {
            let leaf = name.rsplit('.').next().unwrap_or(name).trim();
            if !leaf.is_empty() && !leaf.contains(char::is_whitespace) {
                sink.reference(target, leaf, ReferenceKind::Call, false);
            }
        }
    }
}

/// The declared name: `greet(name)` -> `greet`, `MyApp.Worker` kept whole.
fn first_argument(sink: &Sink<'_>, node: Node<'_>) -> Option<String> {
    // The grammar exposes `arguments` as a sibling node, not a field on `call`.
    let mut cursor = node.walk();
    let arguments = node
        .children(&mut cursor)
        .find(|child| child.kind() == "arguments")?;
    let first = arguments.named_child(0)?;
    let text = sink.text(first).trim();
    let name = text.split('(').next().unwrap_or(text).trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}
