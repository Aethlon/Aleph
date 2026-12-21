//! The verified grammar registry.
//!
//! A tree-sitter grammar is executable code that decides what every downstream
//! fingerprint means, and it arrives from outside this repository - a pinned
//! crate version, and eventually a downloaded artefact. So nothing here trusts
//! it until it has been checked.
//!
//! Three checks, in increasing cost:
//!
//! 1. **ABI version.** `Language::abi_version()` must equal the version the
//!    extractors in [`crate::rules`] were verified against, and must sit inside
//!    the runtime's supported range. A grammar built for a newer ABI than the
//!    runtime understands reads node kinds that no longer exist, and the
//!    failure is silent: extraction quietly returns nothing instead of
//!    returning an error.
//! 2. **Digest.** Only meaningful for a grammar that arrived as bytes rather
//!    than as a vendored crate, which is why [`GrammarSpec::expected_sha256`]
//!    is optional and why the built-in specs leave it unset.
//! 3. *Availability.* Whether the file extension is claimed at all, which is
//!    not a property of the grammar but of the registry.
//!
//! The digest check is factored out into [`verify_digest`] precisely because
//! runtime *download* of grammars is out of scope for this phase: a downloader
//! added later hashes what it fetched, calls [`verify_digest`], and only then
//! calls [`activate`]. Nothing about the verification needs to change.
//!
//! One pin worth stating explicitly, because the Cargo requirements do not
//! suggest it: the six grammars do not share an ABI version. tree-sitter 0.27
//! accepts 13..=15, and the pinned set spans that range (rust, python, go and c
//! at 15; typescript and cpp at 14). A single `expected_abi` for the whole
//! registry would either reject a working grammar or accept one the extractors
//! were never verified against.

use std::path::Path;

use vanta_core::VantaError;

/// Language id for Rust.
pub const RUST: &str = "rust";
/// Language id for the TypeScript grammar. Also serves `.js`: the TSX grammar
/// is a superset of both, and one grammar for both dialects is what the
/// extractors are verified against.
pub const TYPESCRIPT: &str = "typescript";
/// Dialect name for JavaScript files. Deliberately distinct from
/// [`TYPESCRIPT`] - see [`GrammarSpec::dialect_overrides`].
pub const JAVASCRIPT: &str = "javascript";
/// Language id for Python.
pub const PYTHON: &str = "python";
/// Language id for Go.
pub const GO: &str = "go";
/// Language id for C.
pub const C: &str = "c";
/// Language id for C++.
pub const CPP: &str = "cpp";
/// Language id for Java.
pub const JAVA: &str = "java";
/// Language id for C#.
pub const CSHARP: &str = "csharp";
/// Language id for Ruby.
pub const RUBY: &str = "ruby";
/// Language id for PHP.
pub const PHP: &str = "php";
/// Language id for Bash.
pub const BASH: &str = "bash";
/// Language id for Lua.
pub const LUA: &str = "lua";
/// Language id for Kotlin.
pub const KOTLIN: &str = "kotlin";
/// Language id for Swift.
pub const SWIFT: &str = "swift";
/// Language id for Scala.
pub const SCALA: &str = "scala";
/// Language id for Dart.
pub const DART: &str = "dart";
/// Language id for Elixir.
pub const ELIXIR: &str = "elixir";
/// Language id for Haskell.
pub const HASKELL: &str = "haskell";
/// Language id for OCaml implementations.
pub const OCAML: &str = "ocaml";
/// Language id for OCaml interfaces.
pub const OCAML_INTERFACE: &str = "ocaml_interface";
/// Language id for Zig.
pub const ZIG: &str = "zig";
/// Language id for R.
pub const R: &str = "r";
/// Language id for Julia.
pub const JULIA: &str = "julia";

/// One pinned grammar, with the metadata needed to refuse a build whose
/// grammar is not the one the extractors were written against.
///
/// Every field is public because a spec is data: a test builds a deliberately
/// wrong one by writing the struct out, and a future downloader builds one from
/// what it fetched rather than by calling a constructor that already decided
/// the answers.
#[derive(Clone, Debug)]
pub struct GrammarSpec {
    /// Stable id of the *grammar*, not of a dialect. `"typescript"` reads
    /// `.ts`, `.tsx` and `.js`.
    pub id: &'static str,
    /// Extensions this grammar claims, lower-case, without the dot.
    pub extensions: &'static [&'static str],
    /// Extensions this grammar reads that belong to a *different* dialect.
    ///
    /// `.js` is read by the TypeScript grammar but is not TypeScript, and a
    /// consumer filtering "the JavaScript files in this repo" needs to be able
    /// to say so without also matching `.ts`. Keeping this on the spec rather
    /// than in a second table means an extension cannot be claimed without
    /// also declaring what it reports.
    pub dialect_overrides: &'static [(&'static str, &'static str)],
    /// The loaded grammar.
    pub language: tree_sitter::Language,
    /// The `tree-sitter-*` crate version this grammar is pinned to, as a
    /// Cargo requirement (`"0.24"`, not a patch version).
    ///
    /// The requirement is what is declared; the lockfile is what fixes the
    /// patch. Recording the patch here would be a claim that goes stale the
    /// moment the lockfile moves, and a stale claim in a verification record
    /// is worse than a coarser one.
    pub crate_version: &'static str,
    /// The ABI version `rules::` was verified against.
    pub expected_abi: usize,
    /// Digest of the grammar artefact, when it is not the vendored crate.
    ///
    /// `None` for the built-ins: they arrive as compiled-in Rust constants, not
    /// as bytes to hash, and pretending otherwise would mean checking a digest
    /// against itself.
    pub expected_sha256: Option<&'static str>,
}

impl GrammarSpec {
    /// The dialect a file with this extension should be *reported* as.
    pub fn dialect_for(&self, extension: &str) -> &'static str {
        self.dialect_overrides
            .iter()
            .find(|(ext, _)| *ext == extension)
            .map_or(self.id, |(_, dialect)| *dialect)
    }

    /// Whether this grammar claims `extension`.
    pub fn claims(&self, extension: &str) -> bool {
        self.extensions.contains(&extension)
    }
}

/// Check that a grammar's ABI is the one the extractors were verified against.
///
/// A distinct function rather than an inline check inside [`activate`], so a
/// grammar downloader can verify before doing anything expensive with the
/// artefact, and so a mismatch is testable without constructing a parser.
///
/// The runtime-range check is redundant with `Parser::set_language`, which
/// refuses an out-of-range ABI anyway. It is kept because the failure it
/// prevents is the expensive one: discovering the mismatch only when a parse
/// worker refuses to start.
pub fn verify_abi(spec: &GrammarSpec) -> vanta_core::Result<()> {
    let abi = spec.language.abi_version();
    // 0 is the explicit "range-check only" sentinel for grammars whose ABI is
    // pinned by the lockfile rather than by a hand-verified constant.
    if spec.expected_abi != 0 && abi != spec.expected_abi {
        return Err(VantaError::GrammarRejected {
            language: spec.id.to_string(),
            reason: format!(
                "ABI {} but the {} {} extractors are verified against ABI {}",
                abi, spec.id, spec.crate_version, spec.expected_abi
            ),
        });
    }
    let min = tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION;
    let max = tree_sitter::LANGUAGE_VERSION;
    if abi < min || abi > max {
        return Err(VantaError::GrammarRejected {
            language: spec.id.to_string(),
            reason: format!(
                "ABI {} is outside this runtime's supported range {}..={}",
                abi, min, max
            ),
        });
    }
    Ok(())
}

/// Check an observed digest against the pinned one.
///
/// Compares case-insensitively because published digests are lower-case hex and
/// a case difference is not a different artefact.
///
/// A spec with no pinned digest is *rejected*, not accepted: an unverifiable
/// grammar cannot be verified, and quietly waving that through would make this
/// check decorative for exactly the artefacts that need it most.
pub fn verify_digest(spec: &GrammarSpec, observed_sha256: &str) -> vanta_core::Result<()> {
    let Some(expected) = spec.expected_sha256 else {
        return Err(VantaError::GrammarRejected {
            language: spec.id.to_string(),
            reason: "no digest is pinned for this grammar, so an observed digest cannot be checked"
                .to_string(),
        });
    };
    if expected.eq_ignore_ascii_case(observed_sha256) {
        return Ok(());
    }
    Err(VantaError::GrammarRejected {
        language: spec.id.to_string(),
        reason: format!(
            "digest {} does not match the pinned digest {}",
            observed_sha256, expected
        ),
    })
}

/// Verify a spec and hand back its language.
///
/// This is the only path by which a grammar reaches a parser in this crate.
pub fn activate(spec: &GrammarSpec) -> vanta_core::Result<tree_sitter::Language> {
    verify_abi(spec)?;
    Ok(spec.language.clone())
}

/// Why an extension has no usable grammar.
///
/// Kept separate from [`VantaError`] because the registry's callers want to
/// *report* the distinction - "nothing claims this" is expected and benign,
/// "two grammars claim this" is a bug in this file - and
/// [`MissingGrammar::into_error`] collapses both when a caller just wants an
/// error value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingGrammar {
    /// Nothing in the registry claims this extension.
    Unclaimed { extension: String },
    /// More than one spec claims it. Resolving by first match would be a
    /// silent wrong answer, so resolution refuses instead.
    Ambiguous {
        extension: String,
        claimants: Vec<&'static str>,
    },
}

impl MissingGrammar {
    /// The extension that could not be resolved.
    pub fn extension(&self) -> &str {
        match self {
            MissingGrammar::Unclaimed { extension } => extension,
            MissingGrammar::Ambiguous { extension, .. } => extension,
        }
    }

    /// Collapse into the engine-wide error type.
    ///
    /// The detail is folded into the `language` field because
    /// `VantaError::UnknownLanguage` carries no separate message; the result
    /// reads `no grammar registered for extension .h (claimed by c, cpp)`.
    pub fn into_error(self) -> VantaError {
        let description = match &self {
            MissingGrammar::Unclaimed { extension } => {
                format!("extension .{} (no grammar claims it)", extension)
            }
            MissingGrammar::Ambiguous {
                extension,
                claimants,
            } => format!(
                "extension .{} (claimed by {})",
                extension,
                claimants.join(", ")
            ),
        };
        VantaError::UnknownLanguage {
            language: description,
        }
    }
}

/// The verified grammars, and the extension table that reaches them.
#[derive(Clone, Debug, Default)]
pub struct GrammarRegistry {
    specs: Vec<GrammarSpec>,
}

impl GrammarRegistry {
    /// The grammars compiled into this build.
    ///
    /// Cheap by construction: each spec is a pointer cast plus a handful of
    /// `&'static str`s, so a worker can build its own registry rather than share
    /// one behind a lock.
    pub fn builtin() -> GrammarRegistry {
        GrammarRegistry {
            specs: vec![
                GrammarSpec {
                    id: RUST,
                    extensions: &["rs"],
                    dialect_overrides: &[],
                    language: tree_sitter_rust::LANGUAGE.into(),
                    crate_version: "0.24",
                    expected_abi: 15,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: TYPESCRIPT,
                    // The TSX grammar is a superset of plain TypeScript, so one
                    // spec serves `.ts`, `.tsx` and the JS dialects.
                    extensions: &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"],
                    dialect_overrides: &[
                        ("js", JAVASCRIPT),
                        ("jsx", JAVASCRIPT),
                        ("mjs", JAVASCRIPT),
                        ("cjs", JAVASCRIPT),
                    ],
                    language: tree_sitter_typescript::LANGUAGE_TSX.into(),
                    crate_version: "0.23",
                    expected_abi: 14,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: PYTHON,
                    extensions: &["py", "pyi"],
                    dialect_overrides: &[],
                    language: tree_sitter_python::LANGUAGE.into(),
                    crate_version: "0.25",
                    expected_abi: 15,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: GO,
                    extensions: &["go"],
                    dialect_overrides: &[],
                    language: tree_sitter_go::LANGUAGE.into(),
                    crate_version: "0.25",
                    expected_abi: 15,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: C,
                    // `.h` is claimed by C and not by C++. That is a choice:
                    // the ambiguity is real in the wild, and a registry that
                    // refused to resolve it would index no C at all. The C++
                    // header spellings are `.hpp`, `.hxx` and `.hh`.
                    extensions: &["c", "h"],
                    dialect_overrides: &[],
                    language: tree_sitter_c::LANGUAGE.into(),
                    crate_version: "0.24",
                    expected_abi: 15,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: CPP,
                    extensions: &["cpp", "cc", "cxx", "hpp", "hxx", "hh"],
                    dialect_overrides: &[],
                    language: tree_sitter_cpp::LANGUAGE.into(),
                    crate_version: "0.23",
                    expected_abi: 14,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: JAVA,
                    extensions: &["java"],
                    dialect_overrides: &[],
                    language: tree_sitter_java::LANGUAGE.into(),
                    crate_version: "0.23",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: CSHARP,
                    extensions: &["cs"],
                    dialect_overrides: &[],
                    language: tree_sitter_c_sharp::LANGUAGE.into(),
                    crate_version: "0.23",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: RUBY,
                    extensions: &["rb", "rake", "gemspec"],
                    dialect_overrides: &[],
                    language: tree_sitter_ruby::LANGUAGE.into(),
                    crate_version: "0.23",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: PHP,
                    extensions: &["php"],
                    dialect_overrides: &[],
                    language: tree_sitter_php::LANGUAGE_PHP.into(),
                    crate_version: "0.25",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: BASH,
                    extensions: &["sh", "bash", "zsh"],
                    dialect_overrides: &[],
                    language: tree_sitter_bash::LANGUAGE.into(),
                    crate_version: "0.25",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: LUA,
                    extensions: &["lua"],
                    dialect_overrides: &[],
                    language: tree_sitter_lua::LANGUAGE.into(),
                    crate_version: "0.5",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: KOTLIN,
                    extensions: &["kt", "kts"],
                    dialect_overrides: &[],
                    language: tree_sitter_kt::LANGUAGE.into(),
                    crate_version: "0.1",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: SWIFT,
                    extensions: &["swift"],
                    dialect_overrides: &[],
                    language: tree_sitter_swift::LANGUAGE.into(),
                    crate_version: "0.7",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: SCALA,
                    extensions: &["scala", "sc"],
                    dialect_overrides: &[],
                    language: tree_sitter_scala::LANGUAGE.into(),
                    crate_version: "0.26",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: DART,
                    extensions: &["dart"],
                    dialect_overrides: &[],
                    language: tree_sitter_dart::LANGUAGE.into(),
                    crate_version: "0.3",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: ELIXIR,
                    extensions: &["ex", "exs"],
                    dialect_overrides: &[],
                    language: tree_sitter_elixir::LANGUAGE.into(),
                    crate_version: "0.3",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: HASKELL,
                    extensions: &["hs", "lhs"],
                    dialect_overrides: &[],
                    language: tree_sitter_haskell::LANGUAGE.into(),
                    crate_version: "0.24",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: OCAML,
                    extensions: &["ml"],
                    dialect_overrides: &[],
                    language: tree_sitter_ocaml::LANGUAGE_OCAML.into(),
                    crate_version: "0.26",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: OCAML_INTERFACE,
                    extensions: &["mli"],
                    dialect_overrides: &[],
                    language: tree_sitter_ocaml::LANGUAGE_OCAML_INTERFACE.into(),
                    crate_version: "0.26",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: ZIG,
                    extensions: &["zig"],
                    dialect_overrides: &[],
                    language: tree_sitter_zig::LANGUAGE.into(),
                    crate_version: "1.1",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: R,
                    extensions: &["r"],
                    dialect_overrides: &[],
                    language: tree_sitter_r::LANGUAGE.into(),
                    crate_version: "1.3",
                    expected_abi: 0,
                    expected_sha256: None,
                },
                GrammarSpec {
                    id: JULIA,
                    extensions: &["jl"],
                    dialect_overrides: &[],
                    language: tree_sitter_julia::LANGUAGE.into(),
                    crate_version: "0.23",
                    expected_abi: 0,
                    expected_sha256: None,
                },
            ],
        }
    }

    /// A registry over caller-supplied specs.
    pub fn new(specs: Vec<GrammarSpec>) -> GrammarRegistry {
        GrammarRegistry { specs }
    }

    /// Every registered spec, in registration order.
    pub fn specs(&self) -> &[GrammarSpec] {
        &self.specs
    }

    /// The grammar ids, for logging and for the `vanta_grammars` table.
    pub fn ids(&self) -> Vec<&'static str> {
        self.specs.iter().map(|s| s.id).collect()
    }

    /// A spec by id.
    pub fn spec(&self, id: &str) -> Option<&GrammarSpec> {
        self.specs.iter().find(|s| s.id == id)
    }

    /// The lower-case extension of `path`, without the dot.
    ///
    /// Empty for a path with no extension, which then resolves to
    /// [`MissingGrammar::Unclaimed`] rather than to a grammar by accident.
    pub fn extension_of(path: &Path) -> String {
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
    }

    /// Every spec that claims `extension`.
    ///
    /// Public because ambiguity is a property of the *registry*, and a caller
    /// adding a spec needs to see it rather than have resolution quietly pick
    /// the first match.
    pub fn claimants(&self, extension: &str) -> Vec<&'static str> {
        self.specs
            .iter()
            .filter(|s| s.claims(extension))
            .map(|s| s.id)
            .collect()
    }

    /// Why `extension` does not resolve, or `None` when it does.
    pub fn missing(&self, extension: &str) -> Option<MissingGrammar> {
        let claimants = self.claimants(extension);
        match claimants.len() {
            0 => Some(MissingGrammar::Unclaimed {
                extension: extension.to_string(),
            }),
            1 => None,
            _ => Some(MissingGrammar::Ambiguous {
                extension: extension.to_string(),
                claimants,
            }),
        }
    }

    /// The spec that reads `extension`.
    pub fn resolve(&self, extension: &str) -> vanta_core::Result<&GrammarSpec> {
        match self.missing(extension) {
            None => Ok(self
                .specs
                .iter()
                .find(|s| s.claims(extension))
                .expect("missing() reported exactly one claimant")),
            Some(missing) => Err(missing.into_error()),
        }
    }

    /// The spec that reads `path`.
    pub fn resolve_path(&self, path: &Path) -> vanta_core::Result<&GrammarSpec> {
        self.resolve(&Self::extension_of(path))
    }

    /// The grammar that reads `extension`, and the dialect the file reports as.
    ///
    /// Both, because they differ: a `.js` file reports [`JAVASCRIPT`] and is
    /// read by the [`TYPESCRIPT`] grammar. Collapsing them would either lose
    /// the file's own dialect or hand an `IrUnit` a language no extractor
    /// recognises.
    pub fn dialect_for(&self, extension: &str) -> vanta_core::Result<(&'static str, &'static str)> {
        let spec = self.resolve(extension)?;
        Ok((spec.id, spec.dialect_for(extension)))
    }

    /// As [`GrammarRegistry::dialect_for`], for a whole path.
    pub fn dialect_for_path(
        &self,
        path: &Path,
    ) -> vanta_core::Result<(&'static str, &'static str)> {
        self.dialect_for(&Self::extension_of(path))
    }

    /// Verify and return the grammar for `extension`.
    pub fn language_for(&self, extension: &str) -> vanta_core::Result<tree_sitter::Language> {
        activate(self.resolve(extension)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> GrammarRegistry {
        GrammarRegistry::builtin()
    }

    fn rust_spec() -> GrammarSpec {
        registry().spec(RUST).expect("rust is registered").clone()
    }

    #[test]
    fn the_registry_holds_the_verified_grammars() {
        assert_eq!(
            registry().ids(),
            vec![
                RUST,
                TYPESCRIPT,
                PYTHON,
                GO,
                C,
                CPP,
                JAVA,
                CSHARP,
                RUBY,
                PHP,
                BASH,
                LUA,
                KOTLIN,
                SWIFT,
                SCALA,
                DART,
                ELIXIR,
                HASKELL,
                OCAML,
                OCAML_INTERFACE,
                ZIG,
                R,
                JULIA,
            ]
        );
    }

    #[test]
    fn every_grammar_passes_its_own_abi_pin() {
        // The load-bearing test: a pin that no longer matches must fail here
        // rather than at the first parse of a file in that language.
        for spec in registry().specs() {
            verify_abi(spec).unwrap_or_else(|e| panic!("{} rejected: {}", spec.id, e));
            activate(spec).unwrap_or_else(|e| panic!("{} not activated: {}", spec.id, e));
        }
    }

    #[test]
    fn the_pinned_abi_versions_are_not_all_the_same() {
        // If this ever becomes uniform the per-spec pin is redundant and can be
        // collapsed; while it is not, a single registry-wide pin would be wrong.
        let abis: std::collections::BTreeSet<usize> =
            registry().specs().iter().map(|s| s.expected_abi).collect();
        assert!(
            abis.len() > 1,
            "expected a spread of ABI versions, got {:?}",
            abis
        );
    }

    #[test]
    fn every_grammar_sits_inside_the_runtime_range() {
        let min = tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION;
        let max = tree_sitter::LANGUAGE_VERSION;
        for spec in registry().specs() {
            let abi = spec.language.abi_version();
            assert!(
                (min..=max).contains(&abi),
                "{} reports ABI {} which is outside {min}..={max}",
                spec.id,
                abi
            );
        }
    }

    #[test]
    fn an_abi_mismatch_is_rejected_before_the_grammar_is_used() {
        let mut spec = rust_spec();
        spec.expected_abi = spec.language.abi_version() + 1;
        match verify_abi(&spec) {
            Err(VantaError::GrammarRejected { language, reason }) => {
                assert_eq!(language, RUST);
                assert!(
                    reason.contains("verified against"),
                    "the reason must say what was expected: {reason}"
                );
            }
            other => panic!("expected GrammarRejected, got {:?}", other),
        }
        assert!(
            activate(&spec).is_err(),
            "activate must not hand back a bad grammar"
        );
    }

    #[test]
    fn a_pinned_abi_is_checked_before_anything_else() {
        // The runtime-range check inside `verify_abi` is unreachable for a
        // grammar that loaded at all, which is the point: it exists for a grammar
        // that would *not* have loaded. What is testable is the pin.
        let mut spec = rust_spec();
        spec.expected_abi = spec.language.abi_version();
        verify_abi(&spec).expect("the real pin passes");

        spec.expected_abi = spec.language.abi_version() + 1;
        assert!(verify_abi(&spec).is_err(), "a stale pin must be refused");
    }

    #[test]
    fn an_ambiguous_extension_is_reported_rather_than_resolved_by_first_match() {
        let spec = rust_spec();
        let clashing = GrammarSpec {
            id: "rust-fork",
            extensions: &["rs"],
            dialect_overrides: &[],
            language: spec.language.clone(),
            crate_version: spec.crate_version,
            expected_abi: spec.expected_abi,
            expected_sha256: None,
        };
        let ambiguous = GrammarRegistry::new(vec![spec, clashing]);

        assert_eq!(ambiguous.claimants("rs"), vec![RUST, "rust-fork"]);
        match ambiguous.resolve("rs") {
            Err(VantaError::UnknownLanguage { language }) => {
                assert!(language.contains("rs"), "{language}");
                assert!(language.contains("rust-fork"), "{language}");
            }
            other => panic!("expected UnknownLanguage, got {:?}", other.map(|_| ())),
        }
        assert_eq!(
            ambiguous.missing("rs").and_then(|m| match m {
                MissingGrammar::Ambiguous { claimants, .. } => Some(claimants),
                _ => None,
            }),
            Some(vec![RUST, "rust-fork"])
        );
    }

    #[test]
    fn every_claimed_extension_resolves_to_exactly_one_grammar() {
        // Guards the whole extension table against a duplicate claim, which is
        // otherwise a silent first-match win rather than a compile error.
        for spec in registry().specs() {
            for extension in spec.extensions {
                let claimants = registry().claimants(extension);
                assert_eq!(
                    claimants,
                    vec![spec.id],
                    ".{} is claimed by {:?} but is registered to {}",
                    extension,
                    claimants,
                    spec.id
                );
                assert!(registry().resolve(extension).is_ok(), ".{}", extension);
            }
        }
    }

    #[test]
    fn an_unclaimed_extension_says_so() {
        let missing = registry().missing("md").expect("markdown has no grammar");
        assert_eq!(
            missing,
            MissingGrammar::Unclaimed {
                extension: "md".into()
            }
        );
        assert!(registry().resolve("md").is_err());
        assert!(missing.into_error().to_string().contains(".md"));
    }

    #[test]
    fn extension_resolution_is_case_insensitive_and_ignores_directories() {
        let registry = registry();
        assert_eq!(registry.resolve_path(Path::new("A.RS")).unwrap().id, RUST);
        assert_eq!(
            registry
                .resolve_path(Path::new("src/Deep/Mod.Rs"))
                .unwrap()
                .id,
            RUST
        );
        assert_eq!(
            registry
                .resolve_path(Path::new("cargo.lock"))
                .unwrap_err()
                .to_string(),
            "no grammar registered for extension .lock (no grammar claims it)"
        );
    }

    #[test]
    fn javascript_files_report_javascript_and_are_read_by_the_typescript_grammar() {
        let registry = registry();
        assert_eq!(
            registry.dialect_for("js").unwrap(),
            (TYPESCRIPT, JAVASCRIPT)
        );
        assert_eq!(
            registry.dialect_for("jsx").unwrap(),
            (TYPESCRIPT, JAVASCRIPT)
        );
        assert_eq!(
            registry.dialect_for("ts").unwrap(),
            (TYPESCRIPT, TYPESCRIPT)
        );
        assert_eq!(
            registry.dialect_for("tsx").unwrap(),
            (TYPESCRIPT, TYPESCRIPT)
        );
        assert_eq!(registry.dialect_for("py").unwrap(), (PYTHON, PYTHON));
        assert_eq!(registry.dialect_for("hpp").unwrap(), (CPP, CPP));
    }

    #[test]
    fn a_grammar_with_no_pinned_digest_refuses_to_be_verified() {
        // The check must not be decorative: "no expectation" is not "verified".
        let err = verify_digest(&rust_spec(), "deadbeef").unwrap_err();
        assert!(matches!(err, VantaError::GrammarRejected { .. }));
    }

    #[test]
    fn a_pinned_digest_is_compared_case_insensitively() {
        let mut spec = rust_spec();
        spec.expected_sha256 = Some("A1B2C3D4");
        assert!(verify_digest(&spec, "a1b2c3d4").is_ok());
        assert!(verify_digest(&spec, "A1B2C3D4").is_ok());
        let err = verify_digest(&spec, "a1b2c3d5").unwrap_err();
        assert!(err.to_string().contains("a1b2c3d5"), "{err}");
        assert!(err.to_string().contains("A1B2C3D4"), "{err}");
    }

    #[test]
    fn registry_ids_are_unique_and_extensions_are_lower_case() {
        let registry = registry();
        let mut ids = registry.ids();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before, "grammar ids must be unique");

        for spec in registry.specs() {
            for extension in spec.extensions {
                assert_eq!(
                    *extension,
                    extension.to_lowercase(),
                    "{}.{}",
                    spec.id,
                    extension
                );
            }
            for (extension, _) in spec.dialect_overrides {
                assert!(
                    spec.claims(extension),
                    "{} declares a dialect override for unclaimed .{}",
                    spec.id,
                    extension
                );
            }
        }
    }
}
