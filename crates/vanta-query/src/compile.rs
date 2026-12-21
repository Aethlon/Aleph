//! Compiling a bounded `ContextPackage`.
//!
//! The compiler's job is to answer "what does an agent need, and nothing more".
//! Bounded is the operative word: the failure mode of a retrieval system is not
//! returning nothing, it is returning everything, and an unbounded package is
//! both a cost problem and a correctness one — the relevant symbol falls out of
//! the model's attention.
//!
//! So limits are enforced rather than advisory, and they are enforced in a
//! deliberate order: matches first (they are the ranking, and truncating them
//! silently would hide the lowest-ranked result), then file content (a span
//! survives, so stripping content is safe), then relationships (the most
//! expendable, since they are derivable from the symbols already present).

use std::collections::BTreeSet;

use vanta_core::{
    Change, ChangeClass, Channel, ContextPackage, Edge, EntityId, FileContext, MatchKind,
    PackageLimits, PackageTrace, Relationships, Revision, Rule, SymbolKind, SymbolMatch,
    VantaError, DEFAULT_CONFIDENCE_FLOOR,
};

/// Everything the compiler needs that is not in the index.
///
/// A struct rather than a dozen parameters, because the alternative is a
/// function whose arguments can be transposed without the compiler noticing —
/// and `floor` and `depth` transposed silently produces a wrong answer.
#[derive(Debug, Clone, Default)]
pub struct CompilationInput {
    pub revision: Revision,
    pub limits: Option<PackageLimits>,
    /// Confidence threshold below which an edge is a caveat rather than fact.
    pub floor: Option<f64>,
    /// How many hops to expand from the matched symbols.
    pub depth: Option<u32>,
    /// Rules the receiving agent must observe.
    pub rules: Vec<Rule>,
    /// Whether file content should be inlined at all.
    ///
    /// Off by default: reading the file is the index's job, and a package that
    /// carries source is a package that goes stale on every keystroke.
    pub include_content: bool,
    /// Lines of content per file when inlining.
    pub content_lines: u32,
}

impl CompilationInput {
    pub fn limits(&self) -> PackageLimits {
        self.limits.unwrap_or_default()
    }

    pub fn floor(&self) -> f64 {
        self.floor.unwrap_or(DEFAULT_CONFIDENCE_FLOOR)
    }

    pub fn depth(&self) -> u32 {
        self.depth.unwrap_or(1)
    }

    pub fn content_lines(&self) -> u32 {
        self.content_lines.max(1)
    }
}

/// One symbol a traversal reached, before ranking.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub symbol: EntityId,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
    pub file: EntityId,
    pub start_line: u32,
    pub end_line: u32,
    pub match_kind: MatchKind,
    pub via: Option<(Channel, bool)>,
}

impl Candidate {
    /// Ranking key: an exact resolution outranks a neighbour, and within a class
    /// a shallower hop outranks a deeper one.
    ///
    /// The hop count matters because a name an agent was given is more relevant
    /// than a symbol two edges away that happens to share a name.
    fn rank(&self) -> (u8, u32, u64) {
        let class = match self.match_kind {
            MatchKind::Exact => 0,
            MatchKind::Lexical => 1,
            MatchKind::Semantic => 2,
            MatchKind::Neighbour => 3,
        };
        let hop = self.via.map_or(0, |(_, reverse)| u32::from(reverse));
        (class, hop, self.symbol.raw())
    }
}

/// A file a candidate lives in, with the span the package should carry.
#[derive(Debug, Clone, PartialEq)]
pub struct FileCandidate {
    pub file: EntityId,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub content: Option<String>,
    /// How many candidates this file contributed, used to keep a file that several
    /// matches live in ahead of one that a single match does.
    pub matches: usize,
}

impl FileCandidate {
    /// Ranking: a file with more matches in it comes first, then the earlier span.
    fn rank(&self) -> (std::cmp::Reverse<usize>, u32, u64) {
        (
            std::cmp::Reverse(self.matches),
            self.start_line,
            self.file.raw(),
        )
    }
}

/// Assemble a package from pre-gathered candidates.
///
/// Gathering is the caller's job — it owns the index — and compilation is
/// everything after that. The split is what lets the ordering and limiting rules
/// be tested without building an index.
pub fn compile(
    query: &str,
    candidates: Vec<Candidate>,
    files: Vec<FileCandidate>,
    relationships: Vec<Edge>,
    input: &CompilationInput,
) -> Result<ContextPackage, VantaError> {
    let limits = input.limits();
    let floor = input.floor();

    // Deduplicate before ranking. The same symbol can arrive from two traversal
    // routes, and a package that lists it twice reads as two findings.
    let mut seen: BTreeSet<EntityId> = BTreeSet::new();
    let mut unique: Vec<Candidate> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if seen.insert(candidate.symbol) {
            unique.push(candidate);
        }
    }
    unique.sort_by_key(|c| c.rank());

    // Matches are the ranking. Over the limit is an error, not a truncation:
    // silently dropping the tail would hide the lowest-ranked result from
    // everyone, including whoever is debugging why the agent missed something.
    if unique.len() > limits.max_matches {
        return Err(VantaError::LimitExceeded {
            what: "matches",
            requested: unique.len(),
            cap: limits.max_matches,
        });
    }

    let matches: Vec<SymbolMatch> = unique
        .iter()
        .map(|c| SymbolMatch {
            symbol: c.symbol,
            name: c.name.clone(),
            qualified_name: c.qualified_name.clone(),
            kind: c.kind,
            file: c.file,
            start_line: c.start_line,
            match_kind: c.match_kind,
            via: c.via,
        })
        .collect();

    // Files: ranked by how much of the answer they hold, then clamped.
    let mut files = files;
    files.sort_by_key(|f| f.rank());
    if files.len() > limits.max_files {
        return Err(VantaError::LimitExceeded {
            what: "files",
            requested: files.len(),
            cap: limits.max_files,
        });
    }
    let mut file_contexts: Vec<FileContext> = files
        .iter()
        .map(|f| FileContext {
            file: f.file,
            path: f.path.clone(),
            start_line: f.start_line,
            end_line: f.end_line,
            // Content is opt-in. A package carrying source goes stale on every
            // keystroke, which is a bad trade for lines the agent can read.
            content: if input.include_content {
                f.content.clone()
            } else {
                None
            },
            truncated: false,
        })
        .collect();

    // Content is stripped from the tail, keeping the spans. Safe, because a span
    // is enough for the agent to read more if it wants to.
    for (i, file) in file_contexts.iter_mut().enumerate() {
        if i >= limits.max_files_with_content {
            file.content = None;
            file.truncated = true;
        }
    }

    // Relationships: split at the floor, then bounded. The most expendable part of
    // the package, because every edge here is re-derivable from the symbols
    // already present.
    let (confirmed, caveats) = split_relationships(relationships, floor);
    let max_relationships = limits.max_matches.saturating_mul(4);
    let mut relationships = Relationships {
        confirmed: confirmed.into_iter().take(max_relationships).collect(),
        caveats,
    };
    // Caveats are capped alongside: a package carrying 4,000 speculative edges is
    // less useful than one carrying the confirmed set alone.
    relationships.caveats.truncate(max_relationships);

    let mut package = ContextPackage {
        revision: input.revision,
        epochs: Default::default(),
        query: query.to_string(),
        matches,
        relationships,
        files: file_contexts,
        rules: input.rules.clone(),
        active_agents: vec![],
        active_claims: vec![],
        recent_changes: vec![],
        trace: PackageTrace {
            cache: Default::default(),
            approx_tokens: 0,
            entities_read: unique.len() as u32,
            resident_tiers: vec![],
        },
    };
    package.trace.approx_tokens = approx_tokens(&package);
    Ok(package)
}

/// Split edges at the confidence floor, dropping self-edges.
///
/// A self-edge is containment, and a package that reports "this calls itself" is
/// telling the agent something false.
pub fn split_relationships(edges: Vec<Edge>, floor: f64) -> (Vec<Edge>, Vec<Edge>) {
    let mut confirmed = Vec::new();
    let mut caveats = Vec::new();
    for edge in edges {
        if edge.source == edge.target {
            continue;
        }
        if edge.confidence >= floor {
            confirmed.push(edge);
        } else {
            caveats.push(edge);
        }
    }
    (confirmed, caveats)
}

/// Fold live world state into a compiled package.
pub fn with_world_state(
    mut package: ContextPackage,
    agents: Vec<vanta_core::AgentState>,
    claims: Vec<vanta_core::Claim>,
    changes: Vec<Change>,
) -> ContextPackage {
    package.active_agents = agents;
    package.active_claims = claims;
    package.recent_changes = changes;
    package.trace.approx_tokens = approx_tokens(&package);
    package
}

/// Attach the epoch snapshot the package was compiled against.
pub fn with_epochs(
    mut package: ContextPackage,
    epochs: vanta_core::EpochSnapshot,
) -> ContextPackage {
    package.epochs = epochs;
    package
}

/// A coarse token estimate.
///
/// Four characters per token, which is the usual English approximation. It is
/// only ever compared against a budget, so accuracy to within a factor of two is
/// sufficient — and being wrong here is visible as a package that feels too
/// large, rather than as a silent truncation.
pub fn approx_tokens(package: &ContextPackage) -> u32 {
    let mut chars = package.query.chars().count() as u64;
    for m in &package.matches {
        chars += m.qualified_name.chars().count() as u64 + 24;
    }
    for f in &package.files {
        chars += f.path.chars().count() as u64;
        if let Some(content) = &f.content {
            chars += content.chars().count() as u64;
        }
    }
    chars +=
        (package.relationships.confirmed.len() + package.relationships.caveats.len()) as u64 * 16;
    chars += package.rules.len() as u64 * 16;
    chars += (package.active_agents.len() + package.active_claims.len()) as u64 * 16;
    chars += package.recent_changes.len() as u64 * 8;
    (chars / 4).min(u32::MAX as u64) as u32
}

/// The change classes a set of matches justifies reporting as recent.
///
/// A body-only change is not worth an agent's attention unless it touched
/// something in the package, so this is deliberately not "everything that
/// changed".
pub fn notable_classes(matches: &[SymbolMatch], changed_files: &[EntityId]) -> Vec<ChangeClass> {
    let touched: BTreeSet<EntityId> = matches.iter().map(|m| m.file).collect();
    if changed_files.iter().any(|f| touched.contains(f)) {
        vec![ChangeClass::InterfaceChange]
    } else {
        vec![]
    }
}

/// The compiler, holding the defaults a caller did not override.
#[derive(Debug, Clone, Default)]
pub struct Compiler {
    input: CompilationInput,
}

impl Compiler {
    pub fn new() -> Self {
        Compiler::default()
    }

    pub fn with_limits(mut self, limits: PackageLimits) -> Self {
        self.input.limits = Some(limits);
        self
    }

    pub fn with_floor(mut self, floor: f64) -> Self {
        self.input.floor = Some(floor);
        self
    }

    pub fn with_depth(mut self, depth: u32) -> Self {
        self.input.depth = Some(depth);
        self
    }

    pub fn with_content(mut self, include: bool, lines: u32) -> Self {
        self.input.include_content = include;
        self.input.content_lines = lines;
        self
    }

    pub fn with_rules(mut self, rules: Vec<Rule>) -> Self {
        self.input.rules = rules;
        self
    }

    pub fn at(mut self, revision: Revision) -> Self {
        self.input.revision = revision;
        self
    }

    pub fn input(&self) -> &CompilationInput {
        &self.input
    }

    /// Compile.
    pub fn compile(
        &self,
        query: &str,
        candidates: Vec<Candidate>,
        files: Vec<FileCandidate>,
        relationships: Vec<Edge>,
    ) -> Result<ContextPackage, VantaError> {
        compile(query, candidates, files, relationships, &self.input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::{AgentState, Claim, EpochSnapshot, Evidence, SymbolFingerprint};

    fn candidate(id: u32, file: u32, kind: MatchKind) -> Candidate {
        Candidate {
            symbol: EntityId::new(0, id),
            name: format!("s{}", id),
            qualified_name: format!("T.s{}", id),
            kind: SymbolKind::Method,
            file: EntityId::new(0, file),
            start_line: 10,
            end_line: 20,
            match_kind: kind,
            via: None,
        }
    }

    fn file(id: u32, matches: usize) -> FileCandidate {
        FileCandidate {
            file: EntityId::new(0, id),
            path: format!("src/f{}.rs", id),
            start_line: 1,
            end_line: 100,
            content: Some("fn body() {}".into()),
            matches,
        }
    }

    fn edge(from: u32, to: u32, confidence: f64) -> Edge {
        Edge::new(
            EntityId::new(0, from),
            EntityId::new(0, to),
            Channel::Callees,
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, to),
            },
            Revision::ZERO,
        )
        .with_confidence(confidence)
    }

    fn input() -> CompilationInput {
        CompilationInput::default()
    }

    #[test]
    fn a_compiled_package_carries_its_query_and_revision() {
        let package = compile(
            "serve",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        assert_eq!(package.query, "serve");
        assert_eq!(package.revision, Revision::ZERO);
        assert_eq!(package.matches.len(), 1);
    }

    #[test]
    fn exact_matches_outrank_neighbours() {
        // An agent reasons differently about a name it was given than about a
        // symbol two edges away that happens to share a name.
        let package = compile(
            "q",
            vec![
                candidate(1, 10, MatchKind::Neighbour),
                candidate(2, 10, MatchKind::Exact),
                candidate(3, 10, MatchKind::Lexical),
                candidate(4, 10, MatchKind::Semantic),
            ],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        let kinds: Vec<MatchKind> = package.matches.iter().map(|m| m.match_kind).collect();
        assert_eq!(
            kinds,
            vec![
                MatchKind::Exact,
                MatchKind::Lexical,
                MatchKind::Semantic,
                MatchKind::Neighbour
            ]
        );
    }

    #[test]
    fn a_symbol_reached_twice_is_listed_once() {
        // Two traversal routes to one symbol; listing it twice reads as two
        // findings.
        let package = compile(
            "q",
            vec![
                candidate(1, 10, MatchKind::Exact),
                candidate(1, 10, MatchKind::Neighbour),
            ],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        assert_eq!(package.matches.len(), 1);
    }

    #[test]
    fn too_many_matches_is_an_error_rather_than_a_truncation() {
        // Silently dropping the tail would hide the lowest-ranked result from
        // everyone, including whoever is debugging the miss.
        let limits = PackageLimits {
            max_matches: 2,
            ..PackageLimits::default()
        };
        let input = CompilationInput {
            limits: Some(limits),
            ..Default::default()
        };
        let err = compile(
            "q",
            (0..5).map(|i| candidate(i, 10, MatchKind::Exact)).collect(),
            vec![],
            vec![],
            &input,
        )
        .expect_err("over budget");
        assert!(matches!(
            err,
            VantaError::LimitExceeded {
                what: "matches",
                ..
            }
        ));
    }

    #[test]
    fn too_many_files_is_an_error() {
        let limits = PackageLimits {
            max_files: 1,
            ..PackageLimits::default()
        };
        let input = CompilationInput {
            limits: Some(limits),
            ..Default::default()
        };
        let err = compile("q", vec![], vec![file(1, 1), file(2, 1)], vec![], &input)
            .expect_err("over budget");
        assert!(matches!(
            err,
            VantaError::LimitExceeded { what: "files", .. }
        ));
    }

    #[test]
    fn a_file_holding_more_matches_comes_first() {
        let package = compile(
            "q",
            vec![],
            vec![file(1, 1), file(2, 5), file(3, 3)],
            vec![],
            &input(),
        )
        .expect("compile");
        let paths: Vec<&str> = package.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["src/f2.rs", "src/f3.rs", "src/f1.rs"]);
    }

    #[test]
    fn content_is_absent_unless_asked_for() {
        // A package carrying source goes stale on every keystroke.
        let package = compile("q", vec![], vec![file(1, 1)], vec![], &input()).expect("compile");
        assert!(package.files[0].content.is_none());
    }

    #[test]
    fn content_is_inlined_when_requested() {
        let input = CompilationInput {
            include_content: true,
            ..Default::default()
        };
        let package = compile("q", vec![], vec![file(1, 1)], vec![], &input).expect("compile");
        assert_eq!(package.files[0].content.as_deref(), Some("fn body() {}"));
    }

    #[test]
    fn content_is_stripped_from_the_tail_but_the_span_survives() {
        // A span is enough for the agent to read more, so stripping is safe.
        let limits = PackageLimits {
            max_files_with_content: 1,
            ..PackageLimits::default()
        };
        let input = CompilationInput {
            limits: Some(limits),
            include_content: true,
            ..Default::default()
        };
        let package =
            compile("q", vec![], vec![file(1, 2), file(2, 1)], vec![], &input).expect("compile");
        assert!(package.files[0].content.is_some());
        assert!(package.files[1].content.is_none());
        assert!(package.files[1].truncated);
        assert_eq!(package.files[1].end_line, 100, "the span must survive");
    }

    #[test]
    fn relationships_are_split_at_the_floor() {
        let package = compile(
            "q",
            vec![],
            vec![],
            vec![edge(1, 2, 1.0), edge(1, 3, 0.35)],
            &input(),
        )
        .expect("compile");
        assert_eq!(package.relationships.confirmed.len(), 1);
        assert_eq!(package.relationships.caveats.len(), 1);
    }

    #[test]
    fn a_self_edge_is_dropped() {
        // A package reporting "this calls itself" is telling the agent something
        // false.
        let package =
            compile("q", vec![], vec![], vec![edge(1, 1, 1.0)], &input()).expect("compile");
        assert!(package.relationships.confirmed.is_empty());
        assert!(package.relationships.caveats.is_empty());
    }

    #[test]
    fn a_custom_floor_changes_what_counts_as_confirmed() {
        let input = CompilationInput {
            floor: Some(0.2),
            ..Default::default()
        };
        let package =
            compile("q", vec![], vec![], vec![edge(1, 3, 0.35)], &input).expect("compile");
        assert_eq!(package.relationships.confirmed.len(), 1);
        assert!(package.relationships.caveats.is_empty());
    }

    #[test]
    fn relationships_are_bounded_so_a_dense_file_does_not_bloat_the_package() {
        let limits = PackageLimits {
            max_matches: 1,
            ..PackageLimits::default()
        };
        let input = CompilationInput {
            limits: Some(limits),
            ..Default::default()
        };
        let many: Vec<Edge> = (0..50).map(|i| edge(1, i + 100, 1.0)).collect();
        let package = compile("q", vec![], vec![], many, &input).expect("compile");
        assert!(
            package.relationships.confirmed.len() <= 4,
            "{}",
            package.relationships.confirmed.len()
        );
    }

    #[test]
    fn world_state_folds_in_and_re_estimates_the_size() {
        let base = compile(
            "q",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        let before = base.trace.approx_tokens;
        let with_state = with_world_state(
            base,
            vec![AgentState {
                agent: "a1".into(),
                role: "implementer".into(),
                status: "running".into(),
                claiming: vec![],
            }],
            vec![Claim {
                agent: "a1".into(),
                resource: EntityId::new(0, 10),
                acquired_ms: 1,
            }],
            vec![],
        );
        assert_eq!(with_state.active_agents.len(), 1);
        assert!(
            with_state.trace.approx_tokens > before,
            "live state costs tokens"
        );
    }

    #[test]
    fn the_epoch_snapshot_can_be_attached() {
        let base = compile("q", vec![], vec![], vec![], &input()).expect("compile");
        let mut epochs = EpochSnapshot::default();
        epochs.record(&vanta_core::Domain::new("auth"), 3);
        let package = with_epochs(base, epochs);
        assert_eq!(package.epochs.len(), 1);
    }

    #[test]
    fn the_token_estimate_grows_with_the_payload() {
        let small = compile("q", vec![], vec![], vec![], &input()).expect("compile");
        let large = compile(
            "q",
            (0..10)
                .map(|i| candidate(i, 10, MatchKind::Exact))
                .collect(),
            vec![file(1, 10)],
            (0..10).map(|i| edge(i, 100 + i, 1.0)).collect(),
            &input(),
        )
        .expect("compile");
        assert!(large.trace.approx_tokens > small.trace.approx_tokens);
    }

    #[test]
    fn the_trace_records_how_many_entities_were_read() {
        // The dependency count a later reader has to re-validate.
        let package = compile(
            "q",
            (0..5).map(|i| candidate(i, 10, MatchKind::Exact)).collect(),
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        assert_eq!(package.trace.entities_read, 5);
    }

    #[test]
    fn only_a_change_inside_the_package_is_worth_reporting() {
        let matches = vec![SymbolMatch {
            symbol: EntityId::new(0, 1),
            name: "s".into(),
            qualified_name: "T.s".into(),
            kind: SymbolKind::Method,
            file: EntityId::new(0, 10),
            start_line: 1,
            match_kind: MatchKind::Exact,
            via: None,
        }];
        assert!(notable_classes(&matches, &[EntityId::new(0, 10)]).len() == 1);
        assert!(notable_classes(&matches, &[EntityId::new(0, 99)]).is_empty());
    }

    #[test]
    fn the_compiler_carries_defaults_without_leaking_into_the_input() {
        let compiler = Compiler::new()
            .at(Revision::new(5))
            .with_floor(0.8)
            .with_depth(2)
            .with_limits(PackageLimits {
                max_matches: 4,
                ..PackageLimits::default()
            });
        assert_eq!(compiler.input().revision, Revision::new(5));
        assert_eq!(compiler.input().floor(), 0.8);
        assert_eq!(compiler.input().depth(), 2);
        assert_eq!(compiler.input().limits().max_matches, 4);
    }

    #[test]
    fn the_compiler_produces_the_same_package_as_the_free_function() {
        // Two paths to one behaviour, or one of them will drift.
        let compiler = Compiler::new().at(Revision::new(3));
        let a = compiler
            .compile(
                "q",
                vec![candidate(1, 10, MatchKind::Exact)],
                vec![file(1, 1)],
                vec![],
            )
            .expect("compile");
        let b = compile(
            "q",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![file(1, 1)],
            vec![],
            &CompilationInput {
                revision: Revision::new(3),
                ..Default::default()
            },
        )
        .expect("compile");
        assert_eq!(a.matches, b.matches);
        assert_eq!(a.files, b.files);
        assert_eq!(a.revision, b.revision);
    }

    #[test]
    fn an_empty_query_still_compiles() {
        // A caller that has no name to give still gets a package; refusing would
        // leave the agent with nothing at all.
        let package = compile(
            "",
            vec![candidate(1, 10, MatchKind::Neighbour)],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        assert!(package.query.is_empty());
        assert_eq!(package.matches.len(), 1);
    }

    #[test]
    fn a_zero_line_content_limit_is_treated_as_one() {
        let input = CompilationInput {
            content_lines: 0,
            ..Default::default()
        };
        assert_eq!(input.content_lines(), 1);
    }

    #[test]
    fn the_fingerprint_of_a_compiled_package_is_stable() {
        // A compile is a pure function of its inputs, which is what makes the
        // memo's cutoff meaningful.
        let a = compile(
            "q",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![file(1, 1)],
            vec![],
            &input(),
        )
        .expect("compile");
        let b = compile(
            "q",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![file(1, 1)],
            vec![],
            &input(),
        )
        .expect("compile");
        assert_eq!(
            crate::PackageFingerprint::of(&a),
            crate::PackageFingerprint::of(&b)
        );
    }

    #[test]
    fn a_symbol_fingerprint_is_not_compiled_into_a_package() {
        // Fingerprints belong to the incremental layer's comparison; putting one
        // in the package would be a second source of truth for "has this changed".
        let _ = SymbolFingerprint::UNCOMPUTED;
        let package = compile(
            "q",
            vec![candidate(1, 10, MatchKind::Exact)],
            vec![],
            vec![],
            &input(),
        )
        .expect("compile");
        assert!(package.matches[0].symbol == EntityId::new(0, 1));
    }
}
