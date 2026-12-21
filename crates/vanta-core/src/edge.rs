//! Typed relationships with explicit confidence and provenance.
//!
//! Not every edge VANTA can extract deserves equal trust. An `import` of a
//! literal module path is a fact; a call reached through a dynamic dispatch in
//! Python or JavaScript is an inference. Flattening both to 1.0 makes a
//! JavaScript refactor look like a codebase-wide structural event, and
//! flattening both to the same lower number makes the index useless.
//!
//! So confidence travels with the edge, it gates impact propagation, and the
//! edges it gates are still *shown* - just as caveats rather than as fact.

use serde::{Deserialize, Serialize};

use crate::channel::Channel;
use crate::id::EntityId;
use crate::revision::Revision;

/// Default threshold below which an edge is recorded but does not drive the
/// impact frontier.
///
/// Chosen so that the relationship kinds VANTA extracts with certainty (direct
/// imports, statically-resolved calls, resolved type uses) sit well above it
/// and the genuinely speculative ones (dynamic dispatch, regex-matched
/// references, cross-language guesses) sit below.
pub const DEFAULT_CONFIDENCE_FLOOR: f64 = 0.5;

/// What the extractor actually saw, which is what makes a low confidence
/// reviewable rather than merely low.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    /// Resolved to a concrete declaration: a literal import specifier or a
    /// statically-bound call target.
    ResolvedSymbol { symbol: EntityId },
    /// The reference was attributed to the enclosing declaration by line span.
    /// Correct for most files, wrong in languages with heavy block scoping.
    SpanAttribution { line: u32 },
    /// Resolved through a module path but not to a declaration.
    ResolvedModule { path: String },
    /// Matched by name only.
    NameMatch { text: String },
    /// A dynamic dispatch site; the target is one of several possibilities.
    DynamicDispatch { candidate_count: u32 },
    /// Derived from a change rather than from source.
    Inferred { reason: String },
}

impl Evidence {
    /// The confidence this evidence kind supports.
    ///
    /// These are defaults, not a range: an individual edge may be adjusted
    /// (see [`Edge::with_confidence`]) when the extractor knows more than its
    /// evidence kind implies, but the floor is what stops a low-confidence
    /// edge from being promoted by accident.
    pub fn base_confidence(&self) -> f64 {
        match self {
            Evidence::ResolvedSymbol { .. } => 1.00,
            Evidence::ResolvedModule { .. } => 0.95,
            Evidence::SpanAttribution { .. } => 0.85,
            Evidence::NameMatch { .. } => 0.60,
            Evidence::Inferred { .. } => 0.50,
            Evidence::DynamicDispatch { .. } => 0.35,
        }
    }

    /// Whether this evidence can be checked by a human against the source.
    pub fn is_reviewable(&self) -> bool {
        matches!(
            self,
            Evidence::SpanAttribution { .. }
                | Evidence::NameMatch { .. }
                | Evidence::DynamicDispatch { .. }
                | Evidence::Inferred { .. }
        )
    }
}

/// One relationship, in one direction, on one channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub source: EntityId,
    pub target: EntityId,
    pub channel: Channel,
    pub confidence: f64,
    pub evidence: Evidence,
    /// The revision at which this edge last changed. A query pinned to an
    /// earlier revision can tell whether the edge it is reasoning about is
    /// still the current one.
    pub revision: Revision,
}

impl Edge {
    /// Build an edge, taking confidence from the evidence kind.
    pub fn new(
        source: EntityId,
        target: EntityId,
        channel: Channel,
        evidence: Evidence,
        revision: Revision,
    ) -> Self {
        let confidence = evidence.base_confidence();
        Edge {
            source,
            target,
            channel,
            confidence,
            evidence,
            revision,
        }
    }

    /// Override the confidence, clamped to `[0, 1]`.
    pub fn with_confidence(mut self, confidence: f64) -> Self {
        self.confidence = confidence.clamp(0.0, 1.0);
        self
    }

    /// Whether this edge may drive impact propagation.
    ///
    /// Self-edges are excluded outright: a symbol always "depends on" itself
    /// through containment, and letting that through would make every
    /// propagation frontier contain the symbol it started from.
    pub fn drives_impact(&self, floor: f64) -> bool {
        self.source != self.target && self.confidence >= floor
    }

    /// Whether this edge is below the floor and so must be surfaced as a
    /// caveat rather than silently dropped.
    pub fn is_caveat(&self, floor: f64) -> bool {
        self.source != self.target && self.confidence < floor
    }

    /// Whether confidence is a valid probability at all.
    pub fn is_well_formed(&self) -> bool {
        (0.0..=1.0).contains(&self.confidence) && !self.confidence.is_nan()
    }
}

/// A set of edges with the floor applied once, so traversal and presentation
/// agree on which edges are fact and which are caveat.
#[derive(Debug, Default, Clone)]
pub struct EdgeSet {
    edges: Vec<Edge>,
}

impl EdgeSet {
    pub fn new() -> Self {
        EdgeSet::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        EdgeSet {
            edges: Vec::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, edge: Edge) {
        self.edges.push(edge);
    }

    pub fn len(&self) -> usize {
        self.edges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Edge> {
        self.edges.iter()
    }

    /// Edges that may drive propagation, i.e. those at or above `floor`.
    pub fn impact_edges(&self, floor: f64) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |e| e.drives_impact(floor))
    }

    /// Edges below the floor. Surfaced to agents as caveats so a speculative
    /// relationship informs the agent's judgement instead of either inflating
    /// the impact frontier or vanishing without trace.
    pub fn caveat_edges(&self, floor: f64) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(move |e| e.is_caveat(floor))
    }

    pub fn with_confidence_floor(&self, floor: f64) -> EdgeSet {
        EdgeSet {
            edges: self.impact_edges(floor).cloned().collect(),
        }
    }
}

impl<'a> IntoIterator for &'a EdgeSet {
    type Item = &'a Edge;
    type IntoIter = std::slice::Iter<'a, Edge>;
    fn into_iter(self) -> Self::IntoIter {
        self.edges.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::EntityId;

    fn a() -> EntityId {
        EntityId::new(0, 1)
    }
    fn b() -> EntityId {
        EntityId::new(0, 2)
    }

    #[test]
    fn confidence_comes_from_the_evidence_kind() {
        let resolved = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::ResolvedSymbol { symbol: b() },
            Revision::ZERO,
        );
        let dynamic = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::DynamicDispatch { candidate_count: 4 },
            Revision::ZERO,
        );
        assert_eq!(resolved.confidence, 1.0);
        assert!(dynamic.confidence < DEFAULT_CONFIDENCE_FLOOR);
    }

    #[test]
    fn a_dynamic_dispatch_edge_is_recorded_but_does_not_propagate() {
        // The behaviour the floor exists for.
        let edge = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::DynamicDispatch { candidate_count: 4 },
            Revision::ZERO,
        );
        assert!(!edge.drives_impact(DEFAULT_CONFIDENCE_FLOOR));
        assert!(edge.is_caveat(DEFAULT_CONFIDENCE_FLOOR));
    }

    #[test]
    fn a_sub_floor_edge_is_still_visible_as_a_caveat() {
        let mut set = EdgeSet::new();
        set.push(Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::DynamicDispatch { candidate_count: 2 },
            Revision::ZERO,
        ));
        set.push(Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::ResolvedSymbol { symbol: b() },
            Revision::ZERO,
        ));
        assert_eq!(set.impact_edges(DEFAULT_CONFIDENCE_FLOOR).count(), 1);
        assert_eq!(set.caveat_edges(DEFAULT_CONFIDENCE_FLOOR).count(), 1);
    }

    #[test]
    fn self_edges_never_drive_impact() {
        // Containment makes every symbol depend on itself; letting that through
        // would make each frontier contain its own seed.
        let edge = Edge::new(
            a(),
            a(),
            Channel::Dependencies,
            Evidence::ResolvedSymbol { symbol: a() },
            Revision::ZERO,
        );
        assert!(!edge.drives_impact(0.0));
        assert!(!edge.is_caveat(0.0));
    }

    #[test]
    fn confidence_override_is_clamped() {
        let edge = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::NameMatch { text: "x".into() },
            Revision::ZERO,
        )
        .with_confidence(9.0);
        assert_eq!(edge.confidence, 1.0);
        let low = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::NameMatch { text: "x".into() },
            Revision::ZERO,
        )
        .with_confidence(-3.0);
        assert_eq!(low.confidence, 0.0);
    }

    #[test]
    fn well_formedness_rejects_nan() {
        let mut edge = Edge::new(
            a(),
            b(),
            Channel::Callees,
            Evidence::NameMatch { text: "x".into() },
            Revision::ZERO,
        );
        assert!(edge.is_well_formed());
        edge.confidence = f64::NAN;
        assert!(!edge.is_well_formed());
    }

    #[test]
    fn filtering_preserves_the_strong_edges_only() {
        let mut set = EdgeSet::new();
        for i in 0..10u32 {
            set.push(
                Edge::new(
                    a(),
                    EntityId::new(0, 100 + i),
                    Channel::Callees,
                    Evidence::ResolvedSymbol {
                        symbol: EntityId::new(0, 100 + i),
                    },
                    Revision::ZERO,
                )
                .with_confidence(if i < 4 { 0.4 } else { 0.9 }),
            );
        }
        let strong = set.with_confidence_floor(DEFAULT_CONFIDENCE_FLOOR);
        assert_eq!(strong.len(), 6);
    }
}
