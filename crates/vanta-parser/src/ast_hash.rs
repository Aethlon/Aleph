//! Structural hashing: the walks that make formatting irrelevant.
//!
//! Three renders of the same tree, all of them folding node kinds and field
//! names, differing only in what they leave out:
//!
//! | render | identifier text | bodies | used for |
//! |---|---|---|---|
//! | [`skeleton`] | yes | kept | `FileFingerprint::ast`, `IrSymbol::behavior` |
//! | [`shape`] | no | kept | a container's own member shape |
//! | [`shape_without_bodies`] | no | pruned at every depth | `IrSymbol::structure` |
//!
//! Token text is excluded for *anonymous* tokens - which is most of what makes a
//! reformat a reformat - but the text of a named leaf is folded in, because a
//! named leaf is an identifier or a literal and both are semantic. This is the
//! judgement that keeps the file hash from being over-normalised: a hash that
//! folded only node kinds would call `let x = 1` and `let x = 2` identical, and
//! `fn a()` and `fn b()` identical too. Punctuation survives because an
//! anonymous token's `kind()` *is* its text, so `a + b` and `a - b` differ even
//! though both are `binary_expression` over the same three named nodes.
//!
//! Comments are skipped wherever they appear, and positions are never folded, so
//! moving a declaration from line 1 to line 400 changes nothing.
//!
//! The walks use an explicit stack rather than recursion. A tree-sitter tree
//! nests as deeply as its source nests - a chained expression ten thousand links
//! long is ten thousand frames - and the AST hash runs on every file in the
//! repository, which is the wrong place to find out about a stack limit.

use tree_sitter::{Node, Tree};
use vanta_core::SymbolFingerprint;

/// Node kinds that carry no structure.
///
/// The names differ per grammar (`comment` in five of them, `line_comment` and
/// `block_comment` in the Rust and Go families, `doc_comment` in Rust,
/// `html_comment` in TSX) and a comment is a comment.
const COMMENT_KINDS: &[&str] = &[
    "comment",
    "line_comment",
    "block_comment",
    "doc_comment",
    "html_comment",
];

/// Whether `kind` is a comment in any of the six grammars.
pub fn is_comment_kind(kind: &str) -> bool {
    COMMENT_KINDS.contains(&kind)
}

/// What a render keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Render {
    /// Fold the text of named leaves.
    pub identifier_text: bool,
    /// How many levels of `body` to descend before pruning.
    ///
    /// `0` prunes every `body` at every depth; `1` keeps the root's own body and
    /// prunes every body nested inside it. The distinction is what separates a
    /// *type's* structure from a *callable's*: a struct's body is its member list,
    /// so pruning it would make `struct { int a; }` and `struct { int b; }` the
    /// same type, while a function's body is behaviour and must always go.
    pub body_depth: u8,
}

impl Render {
    /// Kinds and field names, and named-leaf text.
    pub const SKELETON: Render = Render {
        identifier_text: true,
        body_depth: u8::MAX,
    };
    /// Kinds and field names only.
    pub const SHAPE: Render = Render {
        identifier_text: false,
        body_depth: u8::MAX,
    };
    /// Kinds and field names only, with every `body` field pruned at every depth.
    pub const STRUCTURE: Render = Render {
        identifier_text: false,
        body_depth: 0,
    };
    /// Kinds and field names only, keeping the root's own `body` and pruning
    /// every body nested inside it.
    pub const MEMBERS: Render = Render {
        identifier_text: false,
        body_depth: 1,
    };
}

/// One unit of work on the explicit stack.
struct Step<'tree> {
    node: Node<'tree>,
    /// The field through which the parent reached this node, if any.
    field: Option<&'tree str>,
    /// Whether this is the first surviving child of its parent, which decides
    /// whether a separator is emitted before it.
    ///
    /// Computed over *non-comment* children only: letting a leading comment
    /// consume the "first" slot would make inserting a comment change the
    /// render, which is the exact thing these walks exist to prevent.
    first: bool,
    /// How many enclosing nodes this one sits under, which is what
    /// [`Render::body_depth`] is measured against.
    depth: u8,
}

/// A pending step, or the closing bracket of a node whose children have all
/// been pushed.
///
/// The closing bracket has to be a work item rather than a write, because the
/// stack is last-in-first-out: writing `)` at push time would emit it before any
/// child rendered.
enum Work<'tree> {
    Step(Step<'tree>),
    Close,
}

/// Render a subtree according to `render`.
fn render(root: Node<'_>, source: &str, render: Render) -> String {
    let mut out = String::new();
    let mut stack: Vec<Work<'_>> = vec![Work::Step(Step {
        node: root,
        field: None,
        first: true,
        depth: 0,
    })];

    while let Some(work) = stack.pop() {
        let step = match work {
            Work::Close => {
                out.push(')');
                continue;
            }
            Work::Step(step) => step,
        };

        let node = step.node;
        let depth = step.depth;
        if is_comment_kind(node.kind()) {
            continue;
        }
        if !step.first {
            out.push(',');
        }
        if let Some(field) = step.field {
            out.push_str(field);
            out.push(':');
        }
        out.push_str(node.kind());
        out.push('(');

        // A named leaf is an identifier or a literal, so its text is semantic.
        // An anonymous leaf is punctuation, whose `kind()` already is its text.
        if render.identifier_text && node.is_named() && node.child_count() == 0 {
            if let Ok(text) = node.utf8_text(source.as_bytes()) {
                out.push('=');
                out.push_str(text);
            }
        }

        let mut children: Vec<Step<'_>> = Vec::new();
        for i in 0..node.child_count() {
            let Some(child) = node.child(i) else { continue };
            if is_comment_kind(child.kind()) {
                continue;
            }
            // A `body` is pruned once the render's body budget is spent, which
            // lets a container keep its own member list while every body *inside*
            // that list - a C++ class's inline method, say - is dropped.
            if depth >= render.body_depth && node.field_name_for_child(i) == Some("body") {
                continue;
            }
            children.push(Step {
                node: child,
                field: node.field_name_for_child(i),
                first: children.is_empty(),
                depth: depth.saturating_add(1),
            });
        }
        stack.push(Work::Close);
        // Reversed, because the stack is last-in-first-out and the render must
        // come out in source order.
        stack.extend(children.into_iter().rev().map(Work::Step));
    }

    out
}

/// The tree as kinds, field names and named-leaf text, with comments dropped.
///
/// The input to [`ast_hash`] and the body of an [`IrSymbol::behavior`].
pub fn skeleton(root: Node<'_>, source: &str) -> String {
    render(root, source, Render::SKELETON)
}

/// The tree as kinds and field names, with comments dropped and nothing else
/// left out.
pub fn shape(root: Node<'_>) -> String {
    render(root, "", Render::SHAPE)
}

/// [`shape`] with every `body` field pruned, at every depth.
///
/// What `structure` is. Pruning nested bodies rather than just this node's is
/// what stops a body edit inside one inline method from moving the enclosing
/// class's structure.
pub fn shape_without_bodies(root: Node<'_>) -> String {
    render(root, "", Render::STRUCTURE)
}

/// A container's member list, with every body *inside* it pruned.
///
/// What a type's `structure` folds in after its own body. The distinction from
/// [`shape_without_bodies`] is the point: a class's body is its members, so
/// keeping it is what makes the class's structure sensitive to a member being
/// added or renamed, while pruning the bodies nested inside it is what keeps it
/// insensitive to a body edit in an inline method.
pub fn shape_with_bodies_pruned(root: Node<'_>) -> String {
    render(root, "", Render::MEMBERS)
}

/// The file-level AST hash: `FileFingerprint::ast`.
///
/// Invariant to whitespace, to comments and to a declaration moving to another
/// line. Sensitive to everything else, including identifier and literal text -
/// see the module docs for why that is not over-normalisation.
///
/// Token-exact otherwise. It does *not* normalise semicolons or trailing
/// commas away, even where a language makes them optional, because deciding per
/// language which punctuation is optional is exactly the kind of rule that
/// quietly loses information the first time a formatter changes its mind.
pub fn ast_hash(root: Node<'_>, source: &str) -> u64 {
    SymbolFingerprint::hash_bytes(0, skeleton(root, source).as_bytes())
}

/// [`ast_hash`] for a whole tree.
pub fn tree_ast_hash(tree: &Tree, source: &str) -> u64 {
    ast_hash(tree.root_node(), source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grammar::TYPESCRIPT;

    fn rust_tree(source: &str) -> Tree {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .unwrap();
        parser.parse(source, None).expect("source parses")
    }

    fn hash_of(source: &str) -> u64 {
        tree_ast_hash(&rust_tree(source), source)
    }

    fn python_hash_of(source: &str) -> u64 {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        tree_ast_hash(&parser.parse(source, None).unwrap(), source)
    }

    fn rust_skeleton(source: &str) -> String {
        skeleton(rust_tree(source).root_node(), source)
    }

    fn rust_shape(source: &str) -> String {
        shape(rust_tree(source).root_node())
    }

    fn rust_structure(source: &str) -> String {
        shape_without_bodies(rust_tree(source).root_node())
    }

    #[test]
    fn whitespace_and_formatting_are_not_a_change() {
        // The headline property: `cargo fmt` must be a no-op for the file.
        let tight = "fn add(a:u32,b:u32)->u32{a+b}";
        let pretty = "fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
        assert_eq!(hash_of(tight), hash_of(pretty));
    }

    #[test]
    fn comments_are_not_a_change() {
        let bare = "fn add(a: u32) -> u32 {\n    a\n}\n";
        let commented =
            "fn add(a: u32) -> u32 {\n    // a leading comment\n    /* and a block one */\n    a // trailing\n}\n";
        assert_eq!(hash_of(bare), hash_of(commented));

        let documented = "fn add(a: u32) -> u32 {\n    a\n}\n";
        let doc = "/// Adds.\nfn add(a: u32) -> u32 {\n    a\n}\n";
        assert_eq!(hash_of(documented), hash_of(doc));
    }

    #[test]
    fn a_comment_does_not_consume_the_first_child_slot() {
        // The bug this guards: if a leading comment were skipped *after* the
        // separator had been decided, inserting one would change the render and
        // the whole comment-invariance claim would be false.
        let plain = "fn f() { let x = 1; }\n";
        let commented = "fn f() {\n    // note\n    let x = 1;\n}\n";
        assert_eq!(hash_of(plain), hash_of(commented));
    }

    #[test]
    fn a_real_change_moves_the_hash() {
        let before = "fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
        let after = "fn add(a: u32, b: u32) -> u32 {\n    a - b\n}\n";
        assert_ne!(
            hash_of(before),
            hash_of(after),
            "swapping an operator is a real change"
        );
    }

    #[test]
    fn renaming_an_identifier_moves_the_hash() {
        // The over-normalisation this must not fall into. Folding only node
        // kinds would make `fn a()` and `fn b()` identical.
        assert_ne!(hash_of("fn alpha() {}\n"), hash_of("fn beta() {}\n"));
        assert_ne!(hash_of("let x = 1;\n"), hash_of("let y = 1;\n"));
    }

    #[test]
    fn a_literal_change_moves_the_hash() {
        assert_ne!(hash_of("let x = 1;\n"), hash_of("let x = 2;\n"));
        assert_ne!(
            python_hash_of("x = 'a'\n"),
            python_hash_of("x = 'b'\n"),
            "string literals are named leaves too"
        );
    }

    #[test]
    fn moving_a_declaration_does_not_move_the_hash() {
        let at_top = "fn a() {}\nfn b() {}\n";
        let spaced_out = "\n\n\nfn a() {}\n\n\n\n\nfn b() {}\n\n";
        assert_eq!(hash_of(at_top), hash_of(spaced_out));
    }

    #[test]
    fn reordering_two_declarations_moves_the_hash() {
        // Order *is* structure, unlike whitespace: `use a; use b;` and
        // `use b; use a;` declare the same set in a different order. The file
        // hash is what sees it, before the per-symbol comparison decides that
        // nothing else moved.
        assert_ne!(
            hash_of("use std::fs;\nuse std::io;\n"),
            hash_of("use std::io;\nuse std::fs;\n")
        );
    }

    #[test]
    fn a_struct_and_a_union_of_the_same_shape_are_different() {
        // What `structure` exists to catch: same name, same arity, different
        // declaration kind.
        assert_ne!(
            rust_structure("union Payload { a: u32, b: u32 }\n"),
            rust_structure("struct Payload { a: u32, b: u32 }\n"),
            "structure must distinguish a union from a struct"
        );
    }

    #[test]
    fn pruning_bodies_hides_an_edit_inside_a_nested_body() {
        let before = "struct S;\nimpl S {\n    fn f(&self) -> u32 { 1 }\n}\n";
        let after = "struct S;\nimpl S {\n    fn f(&self) -> u32 { 1 + 1 + 1 }\n}\n";
        assert_eq!(
            rust_structure(before),
            rust_structure(after),
            "a body edit inside an inline method must not move the type's structure"
        );
        assert_ne!(
            rust_skeleton(before),
            rust_skeleton(after),
            "the body skeleton still sees it"
        );
    }

    #[test]
    fn shape_excludes_identifier_text_but_skeleton_includes_it() {
        let alpha = "fn alpha(a: u32) -> u32 { a }\n";
        let beta = "fn beta(a: u32) -> u32 { a }\n";
        assert_eq!(
            rust_structure(alpha),
            rust_structure(beta),
            "a parameter rename must not move structure"
        );
        assert_ne!(rust_skeleton(alpha), rust_skeleton(beta));
    }

    #[test]
    fn shape_keeps_bodies_and_structure_prunes_them() {
        let source = "fn f() -> u32 { 1 }\n";
        let with_body = rust_shape(source);
        let without_body = rust_structure(source);
        assert_ne!(with_body, without_body);
        assert!(with_body.contains("block"), "{}", with_body);
        assert!(!without_body.contains("block"), "{}", without_body);
    }

    #[test]
    fn the_render_carries_the_field_name_before_its_child() {
        let render = rust_skeleton("fn f(a: u32) {}\n");
        assert!(render.starts_with("source_file("), "{}", render);
        assert!(render.contains("function_item("), "{}", render);
        assert!(render.contains("name:identifier(=f)"), "{}", render);
        assert!(render.contains("parameters:"), "{}", render);
        assert!(
            render.contains("type_identifier(=u32)") || render.contains("primitive_type(=u32)"),
            "a parameter type must reach the render: {}",
            render
        );
    }

    #[test]
    fn an_empty_source_still_hashes() {
        assert_ne!(hash_of(""), 0);
        assert_eq!(hash_of(""), hash_of(""));
        assert_eq!(hash_of("   \n\n"), hash_of(""), "whitespace is not a tree");
    }

    #[test]
    fn a_syntax_error_does_not_panic() {
        // tree-sitter recovers from malformed input rather than failing, and
        // extraction has to survive whatever is on disk.
        let broken = "fn f( { ) { struct";
        let tree = rust_tree(broken);
        assert_ne!(ast_hash(tree.root_node(), broken), 0);
        assert!(rust_structure(broken).contains("ERROR") || !rust_structure(broken).is_empty());
    }

    #[test]
    fn comment_kinds_are_recognised_across_the_six_grammars() {
        for kind in [
            "comment",
            "line_comment",
            "block_comment",
            "doc_comment",
            "html_comment",
        ] {
            assert!(is_comment_kind(kind), "{} should be a comment", kind);
        }
        assert!(!is_comment_kind("function_item"));
        assert!(!is_comment_kind("identifier"));
    }

    #[test]
    fn the_render_flags_are_the_documented_four() {
        const {
            assert!(Render::SKELETON.identifier_text);
            assert!(!Render::SHAPE.identifier_text);
            assert!(!Render::STRUCTURE.identifier_text);
            assert!(!Render::MEMBERS.identifier_text);
        }
        // `body_depth` is a budget, not a flag: `u8::MAX` prunes nothing,
        // `0` prunes every body, and `1` keeps the root's own.
        assert_eq!(Render::SKELETON.body_depth, u8::MAX);
        assert_eq!(Render::SHAPE.body_depth, u8::MAX);
        assert_eq!(Render::STRUCTURE.body_depth, 0);
        assert_eq!(Render::MEMBERS.body_depth, 1);
    }

    #[test]
    fn a_container_body_is_kept_while_the_bodies_inside_it_are_pruned() {
        // The property `structure` needs: an inline method's body must not reach
        // the enclosing class, but the method itself must.
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_cpp::LANGUAGE.into())
            .unwrap();
        let source = "class S { public: int f() { return 1; } };\n";
        let tree = parser.parse(source, None).expect("source parses");
        let class = tree.root_node().child(0).unwrap();
        let pruned = shape_without_bodies(class);
        let members = shape_with_bodies_pruned(class);
        assert_ne!(pruned, members, "the member list is only in one of them");
        assert!(
            !members.contains("compound_statement"),
            "the inline body is pruned: {members}"
        );
        // The member is a `function_definition` in the C++ grammar, whether or
        // not it has a body - which is exactly why the body is what has to be
        // pruned: the method is still visible to the class's structure, only its
        // behaviour is not.
        assert!(
            members.contains("function_definition"),
            "the method is kept: {members}"
        );
    }

    #[test]
    fn the_same_rules_hold_in_typescript() {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())
            .unwrap();
        let tight = "function add(a:number,b:number):number{return a+b}";
        let pretty = "function add(a: number, b: number): number {\n  // sum\n  return a + b\n}\n";
        let h1 = tree_ast_hash(&parser.parse(tight, None).unwrap(), tight);
        let h2 = tree_ast_hash(&parser.parse(pretty, None).unwrap(), pretty);
        assert_eq!(h1, h2);

        // The dialect is recorded separately from the grammar that reads it, so
        // the same renderer serves both without conflating them.
        let registry = crate::grammar::GrammarRegistry::builtin();
        assert_eq!(
            registry.dialect_for("ts").unwrap(),
            (TYPESCRIPT, TYPESCRIPT)
        );
        assert_eq!(
            registry.dialect_for("js").unwrap(),
            (TYPESCRIPT, "javascript")
        );
    }
}
