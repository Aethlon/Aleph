//! The VANTA parser facade: verified grammars, a Semantic IR, and multi-level
//! fingerprints.
//!
//! Everything upstream of this crate reads source through tree-sitter. This
//! crate is the wall between that and the rest of VANTA, and it exists for three
//! reasons.
//!
//! **A grammar is not trusted input.** Six grammars decide what every symbol,
//! edge and fingerprint in the repository means, and each one arrives from
//! outside this codebase as a pinned crate version - and eventually as a
//! downloaded artefact. [`grammar`] verifies the ABI version before a grammar is
//! allowed anywhere near a parser, and factors the digest check out so a
//! downloader can use it without touching the rest of this crate.
//!
//! **Six languages are one vocabulary.** Without normalisation, a Go method and a
//! Rust method are different kinds and neither shows up in the other's queries.
//! [`rules`] reads six node-kind vocabularies and emits [`ir::IrUnit`], which is
//! language-neutral by construction: nothing downstream of this crate can see a
//! `tree_sitter::Node`.
//!
//! **A change to bytes is not automatically a change that matters.** Reformatting
//! rewrites every byte in a file and changes nothing that any other symbol can
//! observe. [`ir::IrSymbol::fingerprint`] computes five levels that separate those
//! cases, compared cheapest-first, so propagation stops at the first level that
//! did not move. [`ast_hash`] does the same for a whole file, and is what makes
//! `cargo fmt` a no-op for the index.
//!
//! The layering, and why it is worth the trouble:
//!
//! ```text
//! vanta-core            ids, channels, edges, evidence, fingerprints
//!   vanta-parser        this crate: grammars -> Semantic IR -> fingerprints
//!     vanta-incremental  merkle, batching, the delta engine
//!       vanta-index      sparse influence matrices, the store
//!         vanta-query    memoized queries, ContextPackage
//!           vanta-world  agents, claims, rules, events
//! ```
//!
//! No store, no persistence, no prompt prose. A [`ir::IrUnit`] is a pure function
//! of the bytes it was produced from, which is what makes re-parsing identical
//! content produce a byte-identical fingerprint - and what makes the fingerprint
//! worth comparing.
//!
//! ## Where to start reading
//!
//! * [`grammar`] - what a grammar has to prove before it is used.
//! * [`ir`] - the boundary itself, and the per-level fingerprint contract.
//! * [`rules`] - the six extractors, and the evidence table they share.
//! * [`ast_hash`] - what makes formatting irrelevant.
//! * [`parse`] - budgets, incremental re-parsing, and the tree cache.

pub mod ast_hash;
pub mod documents;
pub mod grammar;
pub mod images;
pub mod ir;
pub mod markdown;
pub mod parse;
pub mod rules;

pub use ast_hash::{ast_hash as ast_hash_of, shape, shape_without_bodies, skeleton};
pub use grammar::{
    activate, verify_abi, verify_digest, GrammarRegistry, GrammarSpec, MissingGrammar, C, CPP, GO,
    JAVASCRIPT, PYTHON, RUST, TYPESCRIPT,
};
pub use ir::{local_entity_id, IrError, IrImport, IrReference, IrSymbol, IrUnit, ReferenceKind};
pub use parse::{
    parse_file_measured, ParseCost, ParseEngine, PendingParse, COLD_PARSE_BUDGET,
    INCREMENTAL_BUDGET,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn the_public_surface_is_reachable_from_the_crate_root() {
        // A cheap guard against a re-export quietly going stale: everything the
        // layering docs promise is here, with the right shape.
        let registry = GrammarRegistry::builtin();
        assert_eq!(registry.ids().len(), 23);
        assert!(verify_abi(registry.spec(RUST).unwrap()).is_ok());

        let source = "pub fn answer() -> u32 { 42 }\n";
        let mut engine = ParseEngine::builtin().expect("the six grammars verify");
        let unit = engine
            .parse_file(Path::new("lib.rs"), source)
            .expect("a cold parse");
        assert_eq!(unit.language, RUST);
        assert_eq!(unit.symbols.len(), 1);
        assert_eq!(unit.symbols[0].kind, vanta_core::SymbolKind::Function);

        let fingerprint = unit
            .symbol("answer")
            .expect("answer is extracted")
            .fingerprint();
        assert_ne!(fingerprint.identity, 0);
        assert!(fingerprint.has_behavior());
    }

    #[test]
    fn the_ast_hash_is_a_pure_function_of_the_bytes() {
        let source = "pub fn answer() -> u32 { 42 }\n";
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("the grammar loads");
        let tree = parser.parse(source, None).expect("source parses");
        let first = ast_hash_of(tree.root_node(), source);
        let second = ast_hash_of(tree.root_node(), source);
        assert_eq!(first, second);
        assert_ne!(
            first,
            ast_hash_of(tree.root_node(), "pub fn answer() -> u32 { 43 }\n")
        );
    }

    #[test]
    fn the_language_ids_are_the_ones_the_registry_uses() {
        assert_eq!(
            [RUST, TYPESCRIPT, JAVASCRIPT, PYTHON, GO, C, CPP],
            [
                "rust",
                "typescript",
                "javascript",
                "python",
                "go",
                "c",
                "cpp"
            ]
        );
    }
}
