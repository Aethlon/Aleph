//! Directory classification and indexing policy.
//!
//! The indexer already had a hardcoded ignore list; this generalises it. The
//! question was never "ignore or not" - it is "how much does this cost to
//! index, and how much is it worth". A vendored `node_modules` and a first-party
//! `src/` are both real code, and conflating them is what makes indexing a
//! monorepo look impossible.

use serde::{Deserialize, Serialize};

/// What a directory is, which determines how it gets indexed.
///
/// Discriminants are persisted; append only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum DirClass {
    /// First-party code. Full index.
    Source = 0,
    /// Machine-written but usually checked in: protobuf output, formatters,
    /// transpiled JS. Fingerprint it so a change is detected, but do not index
    /// its bodies or expand it into the impact frontier.
    Generated = 1,
    /// Third-party code shipped inside the repo. Metadata only, and cold.
    Dependency = 2,
    /// Build output. Never indexed.
    Build = 3,
    /// Tool caches. Never indexed, and safe to delete.
    Cache = 4,
    /// Vendored upstream source. Cold; re-indexed on demand.
    Vendor = 5,
    /// No signal. Treated as `Source` and reported, so the classifier improves
    /// as real-world directories show up.
    Unknown = 6,
}

/// How deeply a class is indexed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Depth {
    /// Not indexed at all.
    Skip,
    /// Path and hash only. A change is detected, nothing is extracted.
    Shallow,
    /// Fully parsed and indexed.
    Full,
}

impl DirClass {
    /// The indexing depth for this class.
    pub const fn depth(self) -> Depth {
        match self {
            DirClass::Build | DirClass::Cache => Depth::Skip,
            DirClass::Dependency => Depth::Shallow,
            DirClass::Generated | DirClass::Vendor | DirClass::Unknown => Depth::Shallow,
            DirClass::Source => Depth::Full,
        }
    }

    /// Whether entities in this class may appear in an impact frontier.
    ///
    /// False for everything but `Source`: propagating a change through 30,000
    /// generated symbols to reach one hand-written caller is the opposite of
    /// what a frontier is for.
    pub const fn propagates(self) -> bool {
        matches!(self, DirClass::Source)
    }

    /// Whether this class is worth keeping in memory rather than on disk.
    pub const fn is_hot_candidate(self) -> bool {
        matches!(self, DirClass::Source)
    }
}

/// Exact directory-name matches, checked against each path component.
const EXACT: &[(&str, DirClass)] = &[
    // build output
    ("target", DirClass::Build),
    ("build", DirClass::Build),
    ("out", DirClass::Build),
    ("dist", DirClass::Build),
    ("dist-newstyle", DirClass::Build),
    ("bin", DirClass::Build),
    ("obj", DirClass::Build),
    ("coverage", DirClass::Build),
    (".next", DirClass::Build),
    (".nuxt", DirClass::Build),
    (".svelte-kit", DirClass::Build),
    (".turbo", DirClass::Build),
    (".astro", DirClass::Build),
    (".remix", DirClass::Build),
    (".vercel", DirClass::Build),
    (".output", DirClass::Build),
    // caches
    (".cache", DirClass::Cache),
    ("__pycache__", DirClass::Cache),
    (".pytest_cache", DirClass::Cache),
    (".mypy_cache", DirClass::Cache),
    (".ruff_cache", DirClass::Cache),
    (".parcel-cache", DirClass::Cache),
    (".terraform", DirClass::Cache),
    (".gradle", DirClass::Cache),
    (".mvn", DirClass::Cache),
    (".angular", DirClass::Cache),
    // VANTA's own derived state. Skipped rather than shallow-indexed: it holds
    // snapshots, spilled tool output and index caches, so indexing it would
    // make the engine observe its own writes and reindex in a loop.
    (".haru", DirClass::Build),
    // dependencies
    ("node_modules", DirClass::Dependency),
    ("bower_components", DirClass::Dependency),
    ("venv", DirClass::Dependency),
    (".venv", DirClass::Dependency),
    ("pods", DirClass::Dependency),
    ("packages", DirClass::Dependency),
    // vendored
    ("vendor", DirClass::Vendor),
    ("third_party", DirClass::Vendor),
    ("thirdparty", DirClass::Vendor),
    ("external", DirClass::Vendor),
];

/// Substrings matched against a lowercase directory name. Checked after the
/// exact table so an exact hit always wins.
const SUBSTRINGS: &[(&str, DirClass)] = &[
    ("generated", DirClass::Generated),
    ("gen-py", DirClass::Generated),
    ("__generated__", DirClass::Generated),
];

/// Classify a path, defaulting an unrecognised directory to [`DirClass::Source`].
///
/// The default is `Source` on purpose. A directory the classifier has never
/// seen - `internal/`, `packages/api/`, a team's own layout - is far more
/// likely to be first-party code than junk, and a false `Source` costs only
/// indexing time while a false `Shallow` silently produces a symbol-less index
/// that nothing reports as broken. Use [`classify_exact`] when the caller needs
/// to know whether classification actually happened.
pub fn classify(rel_path: &str) -> DirClass {
    classify_exact(rel_path).unwrap_or(DirClass::Source)
}

/// Classify a path, returning `None` when nothing in it matched any signal.
///
/// This is the reporting path: it lets the indexer surface "I did not recognise
/// this layout" so the tables above can be extended, without forcing the
/// safe-for-quality default onto callers that only want to measure coverage.
pub fn classify_exact(rel_path: &str) -> Option<DirClass> {
    let normalized = rel_path.replace('\\', "/");
    let mut found: Option<DirClass> = None;

    for component in normalized.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        let lower = component.to_lowercase();

        let class = EXACT
            .iter()
            .find(|(name, _)| *name == lower)
            .map(|(_, c)| *c)
            .or_else(|| {
                SUBSTRINGS
                    .iter()
                    .find(|(needle, _)| lower.contains(needle))
                    .map(|(_, c)| *c)
            });

        let Some(class) = class else { continue };
        found = Some(match (found, class) {
            // Cheapest policy wins, so a build directory inside a dependency
            // tree is still skipped.
            (Some(DirClass::Build), _) | (Some(DirClass::Cache), _) => found.unwrap_or(class),
            (_, DirClass::Build) | (_, DirClass::Cache) => class,
            (Some(prev), next) if prev < next => prev,
            (_, next) => next,
        });
    }

    found
}

/// Classify a file by its own name as well as its directory.
///
/// A generated file can sit inside an otherwise-source directory, and this is
/// the only place that fact is visible.
pub fn classify_file(rel_path: &str) -> DirClass {
    let by_dir = classify(rel_path);
    let file = rel_path.rsplit('/').next().unwrap_or("").to_lowercase();

    // Generated suffixes differ by ecosystem: protoc emits `_pb.go` from Go
    // but `.pb.js` / `.pb.cc` elsewhere, and Dart's codegen uses `.g.dart` for
    // both the part and the whole file. Both separators must be recognised or a
    // generated file lands in `src/` and gets fully indexed.
    let looks_generated = file.ends_with(".generated.rs")
        || file.ends_with(".generated.ts")
        || file.ends_with(".g.dart")
        || file.ends_with("_pb2.py")
        || file.ends_with("_pb2_grpc.py")
        || file.ends_with("_pb.go")
        || file.ends_with("_pb.ts")
        || file.ends_with("_pb.js")
        || file.ends_with(".pb.js")
        || file.ends_with(".pb.cc")
        || file.ends_with(".pb.h")
        || file.ends_with("_pb.d.ts")
        || file.ends_with(".min.js")
        || file.ends_with(".min.css")
        || file.contains(".designer.")
        || file.ends_with(".freezed.dart")
        || file.ends_with(".g.dart");

    if looks_generated {
        return DirClass::Generated;
    }
    by_dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_code_classifies_as_source() {
        assert_eq!(classify_file("src/auth/token.rs"), DirClass::Source);
        assert_eq!(classify_file("frontend/src/lib/api.ts"), DirClass::Source);
    }

    #[test]
    fn build_output_is_skipped() {
        for p in [
            "target/debug/build.rs",
            "frontend/dist/index.js",
            ".next/server/page.js",
            "out/main.js",
        ] {
            assert_eq!(classify_file(p), DirClass::Build, "{}", p);
            assert_eq!(classify_file(p).depth(), Depth::Skip);
        }
    }

    #[test]
    fn caches_are_skipped() {
        assert_eq!(
            classify_file("__pycache__/mod.cpython-311.pyc"),
            DirClass::Cache
        );
        assert_eq!(classify_file(".cache/webpack/1.js"), DirClass::Cache);
    }

    #[test]
    fn dependencies_are_shallow_not_skipped() {
        // The distinction that matters: node_modules has real symbols, and a
        // change there is worth noticing - it is just not worth expanding.
        assert_eq!(
            classify_file("node_modules/react/index.js"),
            DirClass::Dependency
        );
        assert_eq!(
            classify_file("node_modules/react/index.js").depth(),
            Depth::Shallow
        );
    }

    #[test]
    fn a_cache_inside_a_dependency_tree_still_skips() {
        // Cheapest policy wins on a conflict.
        assert_eq!(classify_file("node_modules/.cache/tmp.js"), DirClass::Cache);
    }

    #[test]
    fn vendored_code_is_shallow() {
        assert_eq!(classify_file("vendor/github.com/x/y.go"), DirClass::Vendor);
    }

    #[test]
    fn generated_is_detected_by_directory_name() {
        assert_eq!(classify_file("src/generated/api.py"), DirClass::Generated);
    }

    #[test]
    fn generated_is_detected_by_file_name_inside_a_source_directory() {
        // A generated file dropped into src/ must not be fully indexed.
        for p in [
            "src/api_pb2.py",
            "src/schema_pb.go",
            "src/types.pb.js",
            "src/model.g.dart",
        ] {
            assert_eq!(classify_file(p), DirClass::Generated, "{}", p);
        }
    }

    #[test]
    fn only_source_propagates_impact() {
        assert!(DirClass::Source.propagates());
        for c in [
            DirClass::Generated,
            DirClass::Dependency,
            DirClass::Build,
            DirClass::Cache,
            DirClass::Vendor,
        ] {
            assert!(!c.propagates(), "{:?} must not drive the frontier", c);
        }
    }

    #[test]
    fn unknown_is_treated_as_source_so_nothing_is_silently_lost() {
        // The safe-for-quality default: index it as source. A false Source
        // costs only indexing time; a false Shallow yields a symbol-less index
        // that nothing reports as broken.
        assert_eq!(classify_file("some/new/thing.rs"), DirClass::Source);
        assert_eq!(classify_file("some/new/thing.rs").depth(), Depth::Full);
    }

    #[test]
    fn classify_exact_reports_when_nothing_matched() {
        // The telemetry path, so the tables can be extended from real layouts.
        assert_eq!(classify_exact("src/auth/token.rs"), None);
        assert_eq!(
            classify_exact("node_modules/react/index.js"),
            Some(DirClass::Dependency)
        );
        assert_eq!(classify_exact("target/debug/x.rs"), Some(DirClass::Build));
    }

    #[test]
    fn windows_separators_classify_the_same() {
        assert_eq!(
            classify_file(r"src\auth\token.rs"),
            classify_file("src/auth/token.rs")
        );
    }

    #[test]
    fn haru_own_state_is_not_indexed_as_source() {
        // `.haru` holds derived state, never source. If it were indexed the
        // engine would observe its own writes and reindex in a loop.
        assert_eq!(classify_file(".haru/tool-outputs/x.log"), DirClass::Build);
        assert_eq!(classify_file(".haru/haru.db").depth(), Depth::Skip);
    }
}
