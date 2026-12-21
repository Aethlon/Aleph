//! Content fingerprints for query results.
//!
//! A fingerprint answers one question: *would recompiling this produce the same
//! bytes?* That is narrower than "is the cache entry still current", and the
//! distinction is the whole reason early cutoff works. A save that moves a
//! dependency's internals without changing the answer should not cost a
//! recompile — and cannot be *known* not to, without comparing something.
//!
//! So the fingerprint is a hash of the rendered result, computed from the fields
//! an agent would see, and the cutoff test is an equality check on that hash. It
//! is deliberately *not* derived from revisions or epochs: those say the world
//! moved, this says whether that moved anything observable.

use vanta_core::{
    CacheOutcome, ContextPackage, EntityId, MatchKind, PackageTrace, Revision, SymbolMatch,
};

/// FNV-1a, the primitive every other fingerprint in VANTA is built from.
///
/// The same function as `SymbolFingerprint::hash_bytes`, kept local rather than
/// reached for: a query result is a different kind of thing from a symbol, and a
/// reader comparing the two should see that they are hashed independently.
fn mix(seed: u64, bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0010_0000_0000_10b3;
    let mut h = if seed == 0 { OFFSET } else { seed };
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// Combine a member into an order-independent set hash.
///
/// XOR, so `{a, b}` and `{b, a}` agree: relationship sets have no order, and a
/// package that reported them in a different order each time would look changed
/// when nothing had.
fn fold(seed: u64, item: u64) -> u64 {
    seed ^ item.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// A stable digest of a package's observable content.
///
/// Covers only what a reader would notice: the matches, the relationships, the
/// file spans and their content, the rules, the live state, the changes. It does
/// **not** cover the revision, the epoch snapshot or the trace — those describe
/// *when* the answer was computed, not *what* it says, and including them would
/// make every package unique and defeat cutoff entirely.
///
/// Excluded deliberately, and each exclusion has a reason:
///   * `revision` / `epochs` — the whole point is to compare across them.
///   * `trace` — diagnostics. Including it would make a cache hit and a fresh
///     compile always differ, so a cutoff could never fire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PackageFingerprint(pub u64);

impl PackageFingerprint {
    pub const ZERO: PackageFingerprint = PackageFingerprint(0);

    pub fn value(self) -> u64 {
        self.0
    }

    /// Whether two packages would render identically.
    ///
    /// The early-cutoff test. Equality is the claim; this is the check.
    pub fn matches(&self, other: PackageFingerprint) -> bool {
        self.0 == other.0
    }

    /// Digest a package.
    ///
    /// Every collection is sorted before folding. A package assembled from a
    /// `HashMap` or a `RoaringBitmap` iterates in a stable order within one
    /// build but not across two, and an unstable order would report a change on
    /// every recompile — turning the cutoff into a no-op that still pays for the
    /// recompile.
    pub fn of(package: &ContextPackage) -> PackageFingerprint {
        let mut h = mix(0, b"vanta.package.v1");

        // The query text is content: the same answer to a different question is a
        // different answer.
        h = mix(h, package.query.as_bytes());

        let mut matches: Vec<(u64, u64)> = package
            .matches
            .iter()
            .map(|m| (m.symbol.raw(), match_seed(m)))
            .collect();
        matches.sort_unstable();
        for (symbol, seed) in &matches {
            h = fold(h, mix(*seed, &symbol.to_le_bytes()));
        }

        // Confirmed and caveat relationships are hashed as separate sets, so
        // promoting an edge from caveat to confirmed changes the digest — which
        // it must, because that is a change in what the agent is being told.
        // Domain separation between the two sets, and each set's length folded in
        // with it. Both are load-bearing:
        //
        //   * A bare XOR of both sets makes promoting an edge from caveat to
        //     confirmed *invisible*: the same value enters and leaves, and XOR
        //     cancels. The tags keep the two contributions distinct.
        //   * XOR also loses multiplicity, so a set holding one edge twice folds
        //     to nothing. The length restores it.
        h = fold(
            h,
            seeded_set(SET_CONFIRMED, &package.relationships.confirmed),
        );
        h = fold(h, seeded_set(SET_CAVEATS, &package.relationships.caveats));

        let mut files: Vec<(u64, u64, u32, u32, bool, u64)> = package
            .files
            .iter()
            .map(|f| {
                let content = f
                    .content
                    .as_deref()
                    .map(|c| mix(0, c.as_bytes()))
                    // `None` and `Some("")` must differ: one means "the agent can
                    // read this file", the other means "here is an empty string".
                    .map(|seed| seed | 1u64 << 63)
                    .unwrap_or(0);
                (
                    f.file.raw(),
                    mix(0, f.path.as_bytes()),
                    f.start_line,
                    f.end_line,
                    f.truncated,
                    content,
                )
            })
            .collect();
        files.sort_unstable();
        for (id, path, start, end, truncated, content) in &files {
            let mut seed = *path;
            seed = fold(seed, *id);
            seed = fold(seed, ((*start as u64) << 32) | *end as u64);
            seed = fold(seed, *truncated as u64);
            h = fold(h, mix(*content, &seed.to_le_bytes()));
        }

        let mut rules: Vec<u64> = package
            .rules
            .iter()
            .map(|r| {
                let mut seed = mix(0, r.kind.as_bytes());
                seed = fold(seed, mix(0, r.scope.as_bytes()));
                if let Some(detail) = &r.detail {
                    seed = fold(seed, mix(0, detail.as_bytes()));
                }
                seed
            })
            .collect();
        rules.sort_unstable();
        for rule in rules {
            h = fold(h, rule);
        }

        let mut agents: Vec<u64> = package
            .active_agents
            .iter()
            .map(|a| {
                let mut claims = a.claiming.clone();
                claims.sort_unstable();
                let mut seed = mix(0, a.agent.as_bytes());
                seed = fold(seed, mix(0, a.role.as_bytes()));
                seed = fold(seed, mix(0, a.status.as_bytes()));
                for claim in claims {
                    seed = fold(seed, claim.raw());
                }
                seed
            })
            .collect();
        agents.sort_unstable();
        for agent in agents {
            h = fold(h, agent);
        }

        let mut claims: Vec<u64> = package
            .active_claims
            .iter()
            .map(|c| {
                let mut seed = mix(0, c.agent.as_bytes());
                seed = fold(seed, c.resource.raw());
                seed = fold(seed, c.acquired_ms);
                seed
            })
            .collect();
        claims.sort_unstable();
        for claim in claims {
            h = fold(h, claim);
        }

        let mut changes: Vec<u64> = package
            .recent_changes
            .iter()
            .map(|c| {
                let mut seed = c.revision.value();
                seed = fold(seed, c.file.raw());
                seed = fold(seed, c.class as u64);
                seed
            })
            .collect();
        changes.sort_unstable();
        for change in changes {
            h = fold(h, change);
        }

        // The match count is folded in separately so that two packages with the
        // same *set* of members but different lengths cannot collide. XOR-fold
        // alone loses multiplicity, which a set of ids never has.
        h = fold(h, package.matches.len() as u64);

        PackageFingerprint(h)
    }

    /// Digest just the dependencies, without compiling.
    ///
    /// Tier 2 of invalidation. Recompiling to compute [`PackageFingerprint::of`]
    /// is the expensive path; this says whether recompiling is *likely* to
    /// differ, from the declared inputs alone. It is a prefilter for the cutoff,
    /// not a replacement — a changed dependency whose effect is not observable
    /// gives different digests here and there, and that is precisely the case the
    /// cutoff exists to catch.
    pub fn of_inputs(
        query: &str,
        entities: &[EntityId],
        epochs: &vanta_core::EpochSnapshot,
    ) -> PackageFingerprint {
        let mut h = mix(0, b"vanta.inputs.v1");
        h = mix(h, query.as_bytes());
        let mut sorted = entities.to_vec();
        sorted.sort_unstable();
        for entity in &sorted {
            h = fold(h, entity.raw());
        }
        h = fold(h, sorted.len() as u64);
        // Domains, sorted by name: `HashMap` iteration order is not stable across
        // runs, so folding in iteration order would make the digest of the same
        // state differ between two compiles.
        let mut domains: Vec<(&str, u64)> = epochs
            .domains
            .iter()
            .map(|(d, e)| (d.as_str(), *e))
            .collect();
        domains.sort_unstable();
        for (domain, epoch) in domains {
            h = fold(h, mix(0, domain.as_bytes()));
            h = fold(h, epoch);
        }
        PackageFingerprint(h)
    }
}

fn match_seed(m: &SymbolMatch) -> u64 {
    let mut seed = mix(0, m.name.as_bytes());
    seed = fold(seed, mix(0, m.qualified_name.as_bytes()));
    seed = fold(seed, m.kind as u64);
    seed = fold(seed, m.file.raw());
    seed = fold(seed, m.start_line as u64);
    seed = fold(
        seed,
        match m.match_kind {
            MatchKind::Exact => 1,
            MatchKind::Lexical => 2,
            MatchKind::Semantic => 3,
            MatchKind::Neighbour => 4,
        },
    );
    // `via` is provenance, not content. The same symbol reached by a different
    // route is the same answer to the same question, so including it would make
    // a change in traversal order read as a change in the result — and the
    // cutoff would then miss on every query whose expansion happens to run
    // differently. Deliberately not hashed.
    let _ = m.via;
    seed
}

/// Domain separation tags. Distinct constants, not a counter, so adding a third
/// set later cannot shift an existing one's digest by accident.
const SET_CONFIRMED: u64 = 0x00c0_ffee_0000_0001;
const SET_CAVEATS: u64 = 0x00c0_ffee_0000_0002;

/// A set's digest, separated from every other set's and carrying its size.
fn seeded_set(tag: u64, edges: &[vanta_core::Edge]) -> u64 {
    let mut seed = 0u64;
    for edge in edges {
        let mut item = edge.source.raw();
        item = fold(item, edge.target.raw());
        item = fold(item, edge.channel as u64);
        // Confidence is quantised to 1e-4 before hashing. A raw `f64` would make
        // the cutoff miss on arithmetic noise far below anything an agent could
        // act on, which would silently turn the cutoff off.
        item = fold(item, (edge.confidence * 10_000.0).round() as u64);
        item = fold(item, evidence_seed(&edge.evidence));
        seed = fold(seed, item);
    }
    // The tag goes in as a seed, so an empty set still contributes something
    // distinct from an absent one.
    mix(tag ^ seed, &(edges.len() as u64).to_le_bytes())
}

fn evidence_seed(evidence: &vanta_core::Evidence) -> u64 {
    use vanta_core::Evidence::*;
    match evidence {
        ResolvedSymbol { symbol } => fold(1, symbol.raw()),
        SpanAttribution { line } => fold(2, *line as u64),
        ResolvedModule { path } => fold(3, mix(0, path.as_bytes())),
        NameMatch { text } => fold(4, mix(0, text.as_bytes())),
        DynamicDispatch { candidate_count } => fold(5, *candidate_count as u64),
        Inferred { reason } => fold(6, mix(0, reason.as_bytes())),
    }
}

/// What a cutoff check concluded.
///
/// Split out from the check itself so the caller cannot act on a boolean and lose
/// the reason — "the answer would be the same" and "I did not bother to find
/// out" are very different claims, and collapsing them is how a cache silently
/// stops being correct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CutoffVerdict {
    /// Recompiling would produce the same package. The cached one stands.
    Unchanged(PackageFingerprint),
    /// Recompiling produced something different. The old one is dead.
    Changed {
        before: PackageFingerprint,
        after: PackageFingerprint,
    },
    /// The inputs moved but the cutoff was not attempted, so nothing is known.
    /// The caller must recompile.
    NotAttempted,
}

impl CutoffVerdict {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, CutoffVerdict::Unchanged(_))
    }

    /// Whether the cached package may be reused.
    pub fn may_reuse(&self) -> bool {
        self.is_unchanged()
    }

    pub fn outcome(&self) -> CacheOutcome {
        match self {
            CutoffVerdict::Unchanged(_) => CacheOutcome::CutoffGreen,
            CutoffVerdict::Changed { .. } => CacheOutcome::Revalidated,
            CutoffVerdict::NotAttempted => CacheOutcome::Fresh,
        }
    }
}

/// Decide whether a recompiled package supersedes a cached one.
///
/// Takes the freshly compiled package and the fingerprint recorded when the
/// cached one was built. Nothing is looked up, so this is pure and cheap enough
/// to sit on the hot path.
pub fn check_cutoff(recorded: PackageFingerprint, fresh: &ContextPackage) -> CutoffVerdict {
    let after = PackageFingerprint::of(fresh);
    if recorded.matches(after) {
        CutoffVerdict::Unchanged(after)
    } else {
        CutoffVerdict::Changed {
            before: recorded,
            after,
        }
    }
}

/// Stamp a package's trace with what the cutoff concluded.
///
/// Separate from [`check_cutoff`] so the verdict and the trace cannot disagree:
/// the verdict decides, and this only records it.
pub fn record_verdict(fresh: &mut ContextPackage, recorded: PackageFingerprint) -> CutoffVerdict {
    let verdict = check_cutoff(recorded, fresh);
    fresh.trace.cache = verdict.outcome();
    verdict
}

/// The trace fields that a fingerprint must not depend on, named.
///
/// Exists so the exclusion list in [`PackageFingerprint::of`] is testable rather
/// than a claim in a comment: this returns a trace, and the fingerprint of a
/// package must not move when it does.
pub fn trace_only_fields() -> PackageTrace {
    PackageTrace {
        cache: CacheOutcome::Fresh,
        approx_tokens: 0,
        entities_read: 0,
        resident_tiers: vec![],
    }
}

/// The revision and epoch fields a fingerprint must not depend on.
pub fn provenance_of(package: &ContextPackage) -> (Revision, u64) {
    let mut domains = package.epochs.domains.values().copied().collect::<Vec<_>>();
    domains.sort_unstable();
    let epoch_sum = domains.iter().fold(0u64, |acc, e| acc.wrapping_add(*e));
    (package.revision, epoch_sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::Channel;
    use vanta_core::{
        AgentState, Change, Claim, Edge, Evidence, FileContext, MatchKind, Relationships, Rule,
        SymbolKind, SymbolMatch,
    };

    fn symbol(id: u32, file: u32) -> SymbolMatch {
        SymbolMatch {
            symbol: EntityId::new(0, id),
            name: format!("s{}", id),
            qualified_name: format!("T.s{}", id),
            kind: SymbolKind::Method,
            file: EntityId::new(0, file),
            start_line: 1,
            match_kind: MatchKind::Exact,
            via: None,
        }
    }

    fn edge(from: u32, to: u32, channel: Channel, confidence: f64) -> Edge {
        Edge::new(
            EntityId::new(0, from),
            EntityId::new(0, to),
            channel,
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, to),
            },
            Revision::ZERO,
        )
        .with_confidence(confidence)
    }

    fn package() -> ContextPackage {
        ContextPackage {
            revision: Revision::new(1),
            epochs: vanta_core::EpochSnapshot::default(),
            query: "serve".into(),
            matches: vec![symbol(1, 10), symbol(2, 10)],
            relationships: Relationships::default(),
            files: vec![FileContext {
                file: EntityId::new(0, 10),
                path: "src/server.rs".into(),
                start_line: 1,
                end_line: 40,
                content: Some("fn serve() {}".into()),
                truncated: false,
            }],
            rules: vec![Rule {
                kind: "READ_ONLY".into(),
                scope: "task".into(),
                detail: None,
            }],
            active_agents: vec![AgentState {
                agent: "a1".into(),
                role: "implementer".into(),
                status: "running".into(),
                claiming: vec![EntityId::new(0, 10)],
            }],
            active_claims: vec![Claim {
                agent: "a1".into(),
                resource: EntityId::new(0, 10),
                acquired_ms: 1_000,
            }],
            recent_changes: vec![Change {
                revision: Revision::new(1),
                file: EntityId::new(0, 10),
                class: vanta_core::ChangeClass::InterfaceChange,
            }],
            trace: PackageTrace::default(),
        }
    }

    #[test]
    fn an_identical_package_has_an_identical_fingerprint() {
        assert_eq!(
            PackageFingerprint::of(&package()),
            PackageFingerprint::of(&package())
        );
    }

    #[test]
    fn the_revision_does_not_move_the_fingerprint() {
        // Without this the cutoff could never fire: every recompile is at a later
        // revision by definition.
        let a = package();
        let mut b = package();
        b.revision = Revision::new(99);
        assert_eq!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn the_epoch_snapshot_does_not_move_the_fingerprint() {
        let a = package();
        let mut b = package();
        b.epochs.record(&vanta_core::Domain::new("auth"), 42);
        assert_eq!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn the_trace_does_not_move_the_fingerprint() {
        // A cache hit and a fresh compile differ in `trace.cache`. If that were
        // hashed, no cutoff could ever pass.
        let a = package();
        let mut b = package();
        b.trace = PackageTrace {
            cache: CacheOutcome::Revalidated,
            approx_tokens: 4_000,
            entities_read: 17,
            resident_tiers: vec![vanta_core::Tier::Hot],
        };
        assert_eq!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn the_query_text_does_move_the_fingerprint() {
        let a = package();
        let mut b = package();
        b.query = "handle".into();
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn match_order_does_not_move_the_fingerprint() {
        // The property that makes the cutoff usable at all: two compiles that
        // produce the same *set* must agree, whatever order they enumerated it.
        let a = package();
        let mut b = package();
        b.matches.reverse();
        assert_eq!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_dropped_match_does_move_the_fingerprint() {
        let a = package();
        let mut b = package();
        b.matches.pop();
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_renamed_symbol_does_move_the_fingerprint() {
        let a = package();
        let mut b = package();
        b.matches[0].qualified_name = "T.renamed".into();
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_different_match_kind_moves_the_fingerprint() {
        // An agent can reason differently about a name it resolved exactly than
        // about one it guessed, so the distinction is content, not provenance.
        let a = package();
        let mut b = package();
        b.matches[0].match_kind = MatchKind::Lexical;
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn the_route_a_match_arrived_by_is_not_content() {
        let a = package();
        let mut b = package();
        b.matches[0].via = Some((Channel::Callers, true));
        assert_eq!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_relationship_set_is_order_independent() {
        let a = package();
        let mut b = package();
        b.relationships.confirmed = vec![
            edge(1, 2, Channel::Callees, 1.0),
            edge(1, 3, Channel::TypeUsers, 1.0),
        ];
        let mut c = package();
        c.relationships.confirmed = vec![
            edge(1, 3, Channel::TypeUsers, 1.0),
            edge(1, 2, Channel::Callees, 1.0),
        ];
        assert_eq!(PackageFingerprint::of(&b), PackageFingerprint::of(&c));
        assert_ne!(
            PackageFingerprint::of(&a),
            PackageFingerprint::of(&b),
            "edges are content"
        );
    }

    #[test]
    fn promoting_a_caveat_to_confirmed_moves_the_fingerprint() {
        // The agent is being told something different, so this must register even
        // though the edge itself is unchanged.
        let a = package();
        let mut b = package();
        b.relationships.caveats = vec![edge(1, 9, Channel::Callees, 0.35)];
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));

        let mut promoted = b.clone();
        promoted.relationships.confirmed = vec![edge(1, 9, Channel::Callees, 0.35)];
        promoted.relationships.caveats.clear();
        assert_ne!(
            PackageFingerprint::of(&b),
            PackageFingerprint::of(&promoted)
        );
    }

    #[test]
    fn confidence_is_robust_to_arithmetic_noise() {
        // A 1e-9 wobble from a different summation order is not something an
        // agent could act on, and a cutoff that misses on it is a cutoff that
        // never fires.
        let mut b = package();
        b.relationships.confirmed = vec![edge(1, 2, Channel::Callees, 1.0)];
        let mut c = package();
        c.relationships.confirmed = vec![edge(1, 2, Channel::Callees, 1.0 + 1e-9)];
        assert_eq!(PackageFingerprint::of(&b), PackageFingerprint::of(&c));

        // A real confidence change still registers.
        let mut d = package();
        d.relationships.confirmed = vec![edge(1, 2, Channel::Callees, 0.8)];
        assert_ne!(PackageFingerprint::of(&b), PackageFingerprint::of(&d));
    }

    #[test]
    fn an_absent_content_is_not_an_empty_one() {
        // One means "the agent can read this file", the other means "here is
        // nothing". Collapsing them would tell an agent a file is empty.
        let a = package();
        let mut b = a.clone();
        b.files[0].content = Some(String::new());
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_truncated_file_does_move_the_fingerprint() {
        let a = package();
        let mut b = a.clone();
        b.files[0].truncated = true;
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_moved_span_does_move_the_fingerprint() {
        let a = package();
        let mut b = a.clone();
        b.files[0].end_line = 41;
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn file_order_does_not_move_the_fingerprint() {
        let a = package();
        let mut b = a.clone();
        b.files.push(FileContext {
            file: EntityId::new(0, 11),
            path: "src/other.rs".into(),
            start_line: 1,
            end_line: 5,
            content: Some("x".into()),
            truncated: false,
        });
        let mut c = b.clone();
        c.files.reverse();
        assert_eq!(PackageFingerprint::of(&b), PackageFingerprint::of(&c));
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_claim_moves_the_fingerprint() {
        // Two agents must not be handed the same work silently.
        let a = package();
        let mut b = a.clone();
        b.active_agents.push(AgentState {
            agent: "a2".into(),
            role: "reviewer".into(),
            status: "running".into(),
            claiming: vec![],
        });
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn claim_order_within_an_agent_does_not_move_it() {
        let a = package();
        let mut b = a.clone();
        b.active_agents[0].claiming.push(EntityId::new(0, 11));
        b.active_agents[0].claiming.sort_unstable();
        let mut c = b.clone();
        c.active_agents[0].claiming.reverse();
        assert_eq!(PackageFingerprint::of(&b), PackageFingerprint::of(&c));
    }

    #[test]
    fn a_rule_detail_moves_the_fingerprint() {
        let a = package();
        let mut b = a.clone();
        b.rules[0].detail = Some("must run cargo test".into());
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn a_new_change_record_moves_the_fingerprint() {
        let a = package();
        let mut b = a.clone();
        b.recent_changes.push(Change {
            revision: Revision::new(2),
            file: EntityId::new(0, 11),
            class: vanta_core::ChangeClass::BodyChange,
        });
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn an_empty_package_has_a_stable_fingerprint() {
        let empty = ContextPackage {
            revision: Revision::ZERO,
            epochs: vanta_core::EpochSnapshot::default(),
            query: String::new(),
            matches: vec![],
            relationships: Relationships::default(),
            files: vec![],
            rules: vec![],
            active_agents: vec![],
            active_claims: vec![],
            recent_changes: vec![],
            trace: PackageTrace::default(),
        };
        assert_eq!(
            PackageFingerprint::of(&empty),
            PackageFingerprint::of(&empty)
        );
    }

    #[test]
    fn duplicate_members_are_not_collapsed() {
        // XOR-folding a set loses multiplicity. A duplicate match is a real
        // difference in the payload, so the count is folded in as well.
        let a = package();
        let mut b = a.clone();
        b.matches.push(b.matches[0].clone());
        assert_ne!(PackageFingerprint::of(&a), PackageFingerprint::of(&b));
    }

    #[test]
    fn input_digests_ignore_the_order_of_the_entity_list() {
        let entities = [
            EntityId::new(0, 3),
            EntityId::new(0, 1),
            EntityId::new(0, 2),
        ];
        let reversed = [
            EntityId::new(0, 2),
            EntityId::new(0, 3),
            EntityId::new(0, 1),
        ];
        let empty = vanta_core::EpochSnapshot::default();
        assert_eq!(
            PackageFingerprint::of_inputs("q", &entities, &empty),
            PackageFingerprint::of_inputs("q", &reversed, &empty)
        );
    }

    #[test]
    fn an_input_digest_notices_a_changed_query_or_entity_set() {
        let empty = vanta_core::EpochSnapshot::default();
        let one = [EntityId::new(0, 1)];
        let two = [EntityId::new(0, 1), EntityId::new(0, 2)];
        let base = PackageFingerprint::of_inputs("q", &one, &empty);
        assert_ne!(base, PackageFingerprint::of_inputs("r", &one, &empty));
        assert_ne!(base, PackageFingerprint::of_inputs("q", &two, &empty));
    }

    #[test]
    fn an_input_digest_notices_a_moved_domain() {
        let entities = [EntityId::new(0, 1)];
        let mut before = vanta_core::EpochSnapshot::default();
        before.record(&vanta_core::Domain::new("auth"), 1);
        let mut after = before.clone();
        after.record(&vanta_core::Domain::new("auth"), 2);
        assert_ne!(
            PackageFingerprint::of_inputs("q", &entities, &before),
            PackageFingerprint::of_inputs("q", &entities, &after)
        );
    }

    #[test]
    fn an_input_digest_is_order_independent_across_domains() {
        let entities = [EntityId::new(0, 1)];
        let mut a = vanta_core::EpochSnapshot::default();
        a.record(&vanta_core::Domain::new("auth"), 1);
        a.record(&vanta_core::Domain::new("db"), 2);
        let mut b = vanta_core::EpochSnapshot::default();
        b.record(&vanta_core::Domain::new("db"), 2);
        b.record(&vanta_core::Domain::new("auth"), 1);
        assert_eq!(
            PackageFingerprint::of_inputs("q", &entities, &a),
            PackageFingerprint::of_inputs("q", &entities, &b)
        );
    }

    #[test]
    fn the_cutoff_passes_when_nothing_observable_moved() {
        // The scenario the whole tier exists for: the world moved, the answer did
        // not, and the recompile that discovered this must be free from then on.
        let cached = package();
        let recorded = PackageFingerprint::of(&cached);
        let mut fresh = package();
        fresh.revision = Revision::new(2);
        fresh.epochs.record(&vanta_core::Domain::new("auth"), 9);
        fresh.trace = trace_only_fields();

        let verdict = check_cutoff(recorded, &fresh);
        assert!(verdict.is_unchanged(), "{verdict:?}");
        assert!(verdict.may_reuse());
        assert_eq!(verdict.outcome(), CacheOutcome::CutoffGreen);
    }

    #[test]
    fn the_cutoff_fails_when_the_answer_actually_moved() {
        let cached = package();
        let recorded = PackageFingerprint::of(&cached);
        let mut fresh = package();
        fresh.matches.pop();

        let verdict = check_cutoff(recorded, &fresh);
        assert!(!verdict.is_unchanged());
        assert!(!verdict.may_reuse());
        assert_eq!(verdict.outcome(), CacheOutcome::Revalidated);
    }

    #[test]
    fn a_verdict_names_both_digests_when_it_fails() {
        // A bare boolean would leave nothing to log when a cutoff misbehaves.
        let recorded = PackageFingerprint::of(&package());
        let mut fresh = package();
        fresh.query = "different".into();
        match check_cutoff(recorded, &fresh) {
            CutoffVerdict::Changed { before, after } => {
                assert_eq!(before, recorded);
                assert_eq!(after, PackageFingerprint::of(&fresh));
            }
            other => panic!("expected a change, got {other:?}"),
        }
    }

    #[test]
    fn recording_a_verdict_stamps_the_trace() {
        let recorded = PackageFingerprint::of(&package());
        let mut fresh = package();
        fresh.revision = Revision::new(5);
        let verdict = record_verdict(&mut fresh, recorded);
        assert!(verdict.is_unchanged());
        assert_eq!(fresh.trace.cache, CacheOutcome::CutoffGreen);
    }

    #[test]
    fn a_not_attempted_verdict_does_not_permit_reuse() {
        // "I did not check" must never read as "nothing changed".
        assert!(!CutoffVerdict::NotAttempted.may_reuse());
        assert_eq!(CutoffVerdict::NotAttempted.outcome(), CacheOutcome::Fresh);
    }

    #[test]
    fn fingerprints_survive_a_serialization_round_trip() {
        // A snapshot that loses the digest turns every later cutoff into a miss.
        let fingerprint = PackageFingerprint::of(&package());
        let json = serde_json::to_string(&fingerprint).expect("serialize");
        let back: PackageFingerprint = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, fingerprint);
        assert!(back.matches(fingerprint));
    }

    #[test]
    fn provenance_reads_the_fields_the_fingerprint_excludes() {
        // Named so the exclusion list in the fingerprint and the fields a reader
        // still needs are both in one place.
        let mut p = package();
        p.revision = Revision::new(7);
        p.epochs.record(&vanta_core::Domain::new("auth"), 3);
        let (revision, epoch_sum) = provenance_of(&p);
        assert_eq!(revision, Revision::new(7));
        assert_eq!(epoch_sum, 3);
    }
}
