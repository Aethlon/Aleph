//! Sparse influence matrices.
//!
//! The layer this replaces answered "what depends on this?" with a recursive
//! SQL walk over the whole edge table, per question. A save asks the question of
//! every symbol it touches, so a one-file edit cost the whole repository.
//!
//! Here the answer is a set read. Each channel is a map from subject to a
//! `RoaringBitmap` of objects, so expansion costs the frontier and nothing
//! else. `symbol_reach_is_proportional_to_the_change` is that claim as a test.
//!
//! ## Direction
//!
//! A channel's edges are stored in the direction the extractor saw them, which
//! is not the direction a change travels. A call is recorded caller ? callee on
//! `Callees`, but a signature change propagates to the *caller* — so it reads
//! `Callers` backwards. [`Channel::propagates_reverse`] is the single place that
//! asymmetry is written down, and the walk reads it rather than hard-coding a
//! list, so adding a channel cannot silently invert it.

use std::collections::HashMap;

use roaring::RoaringBitmap;
use vanta_core::{ChangeClass, Channel, EntityId, Evidence, VantaError, CHANNEL_COUNT};

/// What is known about one relationship.
///
/// Held beside the bitmaps rather than inside them: the bitmaps must stay
/// `u32`-keyed to be compact, and the detail is only read when a traversal
/// actually reports an edge — never on a bare membership test.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeDetail {
    pub confidence: f64,
    pub evidence: Evidence,
}

/// The influence matrices, plus the entity rows needed to attribute a symbol.
///
/// `Clone` because a caller that wants to run a whole-index derivation *without*
/// holding the lock that guards this matrix has to be able to copy it out first.
/// Every inner type is cheap to clone relative to a pass over the whole graph
/// (Louvain, Tarjan, a frontier walk), so the copy is never the expensive half.
#[derive(Clone)]
pub struct InfluenceMatrix {
    /// file id ? the symbols it declares.
    file_to_symbols: HashMap<u32, RoaringBitmap>,
    /// symbol id ? the file that declares it.
    symbol_to_file: HashMap<u32, u32>,
    /// channel index ? subject ? objects.
    channels: [HashMap<u32, RoaringBitmap>; CHANNEL_COUNT],
    /// `(channel, subject, object)` ? detail.
    details: HashMap<(u8, u32, u32), EdgeDetail>,
}

/// The default floor, re-exported so callers need not remember the number.
pub const FLOOR: f64 = vanta_core::DEFAULT_CONFIDENCE_FLOOR;

impl InfluenceMatrix {
    pub fn new() -> Self {
        InfluenceMatrix {
            file_to_symbols: HashMap::new(),
            symbol_to_file: HashMap::new(),
            channels: std::array::from_fn(|_| HashMap::new()),
            details: HashMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.file_to_symbols.is_empty() && self.details.is_empty()
    }

    pub fn file_count(&self) -> usize {
        self.file_to_symbols.len()
    }

    pub fn symbol_count(&self) -> u64 {
        self.file_to_symbols.values().map(RoaringBitmap::len).sum()
    }

    pub fn edge_count(&self) -> usize {
        self.details.len()
    }

    /// Declare that `file` contains `symbol`.
    pub fn declare(&mut self, file: EntityId, symbol: EntityId) -> Result<(), VantaError> {
        let file_bits = file
            .to_bits()
            .ok_or(VantaError::IdOutOfRange { id: file.raw() })?;
        let symbol_bits = symbol
            .to_bits()
            .ok_or(VantaError::IdOutOfRange { id: symbol.raw() })?;
        self.file_to_symbols
            .entry(file_bits)
            .or_default()
            .insert(symbol_bits);
        self.symbol_to_file.insert(symbol_bits, file_bits);
        Ok(())
    }

    /// Record an edge in the direction the extractor saw it.
    ///
    /// A self-edge is refused rather than stored. Containment makes every symbol
    /// depend on itself, and letting that through would put the seed of every
    /// traversal inside its own frontier.
    pub fn add_edge(
        &mut self,
        source: EntityId,
        target: EntityId,
        channel: Channel,
        confidence: f64,
        evidence: Evidence,
    ) -> Result<(), VantaError> {
        if source == target {
            return Ok(());
        }
        let s = source
            .to_bits()
            .ok_or(VantaError::IdOutOfRange { id: source.raw() })?;
        let t = target
            .to_bits()
            .ok_or(VantaError::IdOutOfRange { id: target.raw() })?;
        let index = channel as u8;
        self.channels[channel.index()]
            .entry(s)
            .or_default()
            .insert(t);
        self.details.insert(
            (index, s, t),
            EdgeDetail {
                confidence,
                evidence,
            },
        );
        Ok(())
    }

    /// Record both directions of one observed relationship.
    ///
    /// The store keeps the edge once and the matrix keeps it twice, because the
    /// two reads are not symmetric: `Callees` is walked forwards (what does this
    /// call) and `Callers` backwards (who calls this). Deriving one from the
    /// other at traversal time means a second scan of the same channel; keeping
    /// both makes each traversal a single set read.
    pub fn add_symmetric(
        &mut self,
        a: EntityId,
        b: EntityId,
        forward: Channel,
        confidence: f64,
        evidence: Evidence,
    ) -> Result<(), VantaError> {
        self.add_edge(a, b, forward, confidence, evidence.clone())?;
        self.add_edge(b, a, forward.inverse(), confidence, evidence)
    }

    /// Retire both directions of one observed relationship.
    ///
    /// The mirror of [`InfluenceMatrix::add_symmetric`]. Removing only the
    /// forward entry leaves the reverse adjacency live, which is a dangling
    /// neighbour that no row in the store explains.
    pub fn remove_symmetric(&mut self, a: EntityId, b: EntityId, forward: Channel) {
        self.remove_edge(a, b, forward);
        self.remove_edge(b, a, forward.inverse());
    }

    /// Drop an edge. Absent is not an error: a delete may arrive for an edge a
    /// previous batch already removed.
    pub fn remove_edge(&mut self, source: EntityId, target: EntityId, channel: Channel) {
        let (Some(s), Some(t)) = (source.to_bits(), target.to_bits()) else {
            return;
        };
        let index = channel as u8;
        self.details.remove(&(index, s, t));
        if let Some(set) = self.channels[channel.index()].get_mut(&s) {
            set.remove(t);
            if set.is_empty() {
                self.channels[channel.index()].remove(&s);
            }
        }
    }

    /// Drop a file's membership.
    ///
    /// The symbols are not deleted here — a stored reference may still name
    /// them — but they leave every file's set, so no frontier can reach them
    /// through a deleted file.
    pub fn forget_file(&mut self, file: EntityId) {
        if let Some(bits) = file.to_bits() {
            if let Some(symbols) = self.file_to_symbols.remove(&bits) {
                for symbol in symbols.iter() {
                    self.symbol_to_file.remove(&symbol);
                }
            }
        }
    }

    /// Drop a single declaration's membership.
    ///
    /// The relationship rows are **not** touched here, and that is a deliberate
    /// division of labour rather than an omission: the batch that retires a
    /// symbol also carries every edge touching it (in `StoreBatch`'s
    /// `removed_edges`, which the caller obtains from
    /// `vanta_index::Store::reindex_scope`), and re-deriving them here would
    /// mean walking every channel for every symbol — a quadratic sweep to compute
    /// a set the store already knows. An absent symbol is not an error, because a
    /// delete can arrive twice.
    ///
    /// What this does have to clear is `symbol_to_file` and the file's set: those
    /// are what `declare` would otherwise have to overwrite, and leaving them
    /// means a retracted declaration still answers `file_of_symbol` and still
    /// belongs to a file's frontier.
    pub fn forget_symbol(&mut self, symbol: EntityId) {
        let Some(bits) = symbol.to_bits() else {
            return;
        };
        if let Some(file) = self.symbol_to_file.remove(&bits) {
            if let Some(set) = self.file_to_symbols.get_mut(&file) {
                set.remove(bits);
                if set.is_empty() {
                    self.file_to_symbols.remove(&file);
                }
            }
        }
        // A removed declaration must not survive as an adjacency endpoint.
        // `removed_edges` normally covers this, but the index is the thing a
        // traversal reads; leaving a neighbour behind is exactly the dangling
        // state the store-side removal was written to prevent.
        for channel in self.channels.iter_mut() {
            channel.remove(&bits);
            for objects in channel.values_mut() {
                objects.remove(bits);
            }
        }
        self.details
            .retain(|(_, source, target), _| *source != bits && *target != bits);
    }

    pub fn symbols_of(&self, file: EntityId) -> Option<&RoaringBitmap> {
        file.to_bits().and_then(|b| self.file_to_symbols.get(&b))
    }

    pub fn file_of_symbol(&self, symbol: EntityId) -> Option<EntityId> {
        let bits = symbol.to_bits()?;
        self.symbol_to_file
            .get(&bits)
            .map(|f| EntityId::from_raw(*f as u64))
    }

    /// Direct objects on a channel, in the stored direction.
    pub fn objects_on(&self, channel: Channel, subject: EntityId) -> RoaringBitmap {
        subject
            .to_bits()
            .and_then(|b| self.channels[channel.index()].get(&b))
            .cloned()
            .unwrap_or_default()
    }

    /// Direct subjects on a channel, in the stored direction.
    ///
    /// A linear scan of the channel, so it is the expensive direction. It exists
    /// for authoring and verification; traversal goes the other way.
    pub fn subjects_on(&self, channel: Channel, object: EntityId) -> RoaringBitmap {
        let Some(bits) = object.to_bits() else {
            return RoaringBitmap::new();
        };
        let mut out = RoaringBitmap::new();
        for (subject, objects) in &self.channels[channel.index()] {
            if objects.contains(bits) {
                out.insert(*subject);
            }
        }
        out
    }

    pub fn detail(
        &self,
        source: EntityId,
        target: EntityId,
        channel: Channel,
    ) -> Option<&EdgeDetail> {
        let s = source.to_bits()?;
        let t = target.to_bits()?;
        self.details.get(&(channel as u8, s, t))
    }

    /// Subjects with at least one edge on this channel.
    pub fn channel_len(&self, channel: Channel) -> usize {
        self.channels[channel.index()].len()
    }

    /// Total edges on a channel.
    pub fn channel_edges(&self, channel: Channel) -> u64 {
        self.channels[channel.index()]
            .values()
            .map(RoaringBitmap::len)
            .sum()
    }

    /// One hop of propagation.
    ///
    /// Always a forward `objects_on` read, on every channel. That is only true
    /// because `add_symmetric` stores both directions: `Callers` is keyed by the
    /// *callee* with its callers as objects, so "who calls this" is a forward
    /// read like any other.
    ///
    /// [`Channel::propagates_reverse`] describes how the extractor observes an
    /// edge (a call is seen caller ? callee), and is what tells `add_symmetric`
    /// which way to write the mirror. Using it again here would be the mistake
    /// that breaks the fast path: a reverse read is a linear scan of the whole
    /// channel, per node, and it is the difference between a traversal costing the
    /// frontier and one costing the repository.
    fn neighbours(&self, channel: Channel, subject: u32) -> RoaringBitmap {
        self.channels[channel.index()]
            .get(&subject)
            .cloned()
            .unwrap_or_default()
    }

    /// Everything a change to `symbol` reaches, on `channel`.
    ///
    /// One read: the matrix is already stored in the direction every read wants.
    /// `Callers` holds the *callee* as subject and its callers as objects, so
    /// "who is affected by changing this" is a forward read like any other, and
    /// `Channel::propagates_reverse` governs only the mirror `add_symmetric`
    /// writes — not this walk.
    ///
    /// That distinction is worth stating because getting it wrong is silent and
    /// expensive in both directions: reversing it returns *nothing* for the four
    /// channels that matter most, and a frontier that reaches nothing reports
    /// "nothing is affected", which is the most dangerous wrong answer this index
    /// can give.
    ///
    /// A forward read is a single hash lookup per subject, which is why the
    /// traversal costs the frontier rather than the channel.
    pub fn propagating_neighbours(&self, channel: Channel, symbol: EntityId) -> RoaringBitmap {
        let Some(bits) = symbol.to_bits() else {
            return RoaringBitmap::new();
        };
        self.neighbours(channel, bits)
    }

    /// The recorded confidence of an edge, or `None` when there is none.
    pub fn confidence_of(
        &self,
        source: EntityId,
        target: EntityId,
        channel: Channel,
    ) -> Option<f64> {
        self.detail(source, target, channel).map(|d| d.confidence)
    }

    /// Everything the seeds can reach, at or above the floor, up to `depth`.
    ///
    /// The seeds are excluded from the result: a seed that is also a neighbour
    /// must not be reported as affected by itself.
    pub fn frontier(
        &self,
        seeds: &RoaringBitmap,
        channels: &[Channel],
        floor: f64,
        depth: u32,
    ) -> RoaringBitmap {
        let mut reached = seeds.clone();
        let mut frontier = seeds.clone();

        for _ in 0..depth {
            let mut next = RoaringBitmap::new();
            for channel in channels {
                for seed in frontier.iter() {
                    for candidate in self.neighbours(*channel, seed).iter() {
                        let above = self
                            .details
                            .get(&(*channel as u8, seed, candidate))
                            .is_none_or(|d| d.confidence >= floor);
                        if above {
                            next.insert(candidate);
                        }
                    }
                }
            }
            next -= &reached;
            if next.is_empty() {
                break;
            }
            reached |= &next;
            frontier = next;
        }

        reached -= seeds;
        reached
    }

    /// Symbols reached by a change to these files.
    pub fn frontier_for_files(
        &self,
        files: &[EntityId],
        class: ChangeClass,
        floor: f64,
        depth: u32,
    ) -> RoaringBitmap {
        let mut seeds = RoaringBitmap::new();
        for file in files {
            if let Some(symbols) = self.symbols_of(*file) {
                seeds |= symbols;
            }
        }
        if seeds.is_empty() {
            return RoaringBitmap::new();
        }
        self.frontier(&seeds, class.channels(), floor, depth)
    }

    /// Symbols reached by a change to these symbols.
    ///
    /// Named separately from [`InfluenceMatrix::frontier_for_files`] on purpose.
    /// Both take a slice of `EntityId` and the ids are the same type, so a caller
    /// that passes symbols where files belong gets an *empty* frontier and no error
    /// — a benchmark comparing the two would then report a spectacular speedup
    /// because the fast path reached nothing at all.
    pub fn frontier_for_symbols(
        &self,
        symbols: &[EntityId],
        class: ChangeClass,
        floor: f64,
        depth: u32,
    ) -> RoaringBitmap {
        let mut seeds = RoaringBitmap::new();
        for symbol in symbols {
            if let Some(bits) = symbol.to_bits() {
                seeds.insert(bits);
            }
        }
        if seeds.is_empty() {
            return RoaringBitmap::new();
        }
        self.frontier(&seeds, class.channels(), floor, depth)
    }

    /// Every edge from `subject` on `channel`, as indexable triples.
    ///
    /// Used to render a context's relationships, so it does not need to be fast
    /// in the same way — but it does need to respect propagation direction.
    pub fn edges_from(
        &self,
        subject: EntityId,
        channel: Channel,
    ) -> Vec<(EntityId, EntityId, Channel)> {
        let Some(bits) = subject.to_bits() else {
            return Vec::new();
        };
        if channel.propagates_reverse() {
            self.channels[channel.index()]
                .iter()
                .filter(|(_, objects)| objects.contains(bits))
                .map(|(candidate, _)| (EntityId::from_raw(*candidate as u64), subject, channel))
                .collect()
        } else {
            self.channels[channel.index()]
                .get(&bits)
                .map(|objects| {
                    objects
                        .iter()
                        .map(|o| (subject, EntityId::from_raw(o as u64), channel))
                        .collect()
                })
                .unwrap_or_default()
        }
    }

    /// Approximate resident cost, for the budget tier.
    ///
    /// Not exact — a bitmap's compressed size depends on its contents — but it
    /// has to be monotonic in the data and cheap, because the budget is consulted
    /// on every commit.
    pub fn approx_bytes(&self) -> u64 {
        let symbols: u64 = self.file_to_symbols.values().map(RoaringBitmap::len).sum();
        let edges: u64 = self
            .channels
            .iter()
            .flat_map(|c| c.values())
            .map(RoaringBitmap::len)
            .sum();
        // Two terms, because the resident cost has two sources: the compressed
        // bitmaps, and the `HashMap` slots that index them. A single
        // membership-and-edge count divided by a constant was not monotonic at
        // small sizes — one symbol rounds to zero bytes — and a budget consults
        // this on every commit, so "roughly right but occasionally flat" is a bug.
        let memberships = symbols + edges;
        let slots = self.file_to_symbols.len() as u64
            + self.symbol_to_file.len() as u64
            + self.channels.iter().map(|c| c.len() as u64).sum::<u64>();
        memberships / 4 + slots * 24 + (self.details.len() as u64) * 32
    }

    /// Whether a symbol calls anything.
    ///
    /// Read on `Callees`, where the subject is the caller — not "has any
    /// outgoing edge", which is true of any symbol that merely *has* callers and
    /// would make the two directions indistinguishable.
    pub fn calls(&self, symbol: EntityId) -> bool {
        !self.objects_on(Channel::Callees, symbol).is_empty()
    }

    /// Whether anything calls this symbol.
    pub fn is_called(&self, symbol: EntityId) -> bool {
        !self.objects_on(Channel::Callers, symbol).is_empty()
    }

    /// Whether a symbol has any relationship on any channel, in either
    /// direction.
    ///
    /// A diagnostic and a dead-code check, not a query: it scans, so anything on a
    /// hot path wants [`InfluenceMatrix::calls`] or
    /// [`InfluenceMatrix::is_called`] instead.
    pub fn is_connected(&self, symbol: EntityId) -> bool {
        let Some(bits) = symbol.to_bits() else {
            return false;
        };
        self.channels
            .iter()
            .any(|c| c.contains_key(&bits) || c.values().any(|objects| objects.contains(bits)))
    }
}

impl Default for InfluenceMatrix {
    fn default() -> Self {
        InfluenceMatrix::new()
    }
}

pub(crate) type ConfidenceSplit = (
    Vec<(EntityId, EntityId, Channel)>,
    Vec<(EntityId, EntityId, Channel)>,
);

/// Split a channel's edges into traversal-eligible and caveat.
///
/// Computed once here so traversal and presentation cannot disagree about which
/// relationships are fact.
pub fn partition_by_confidence<'a>(
    edges: impl Iterator<Item = (EntityId, EntityId, Channel, &'a EdgeDetail)>,
    floor: f64,
) -> ConfidenceSplit {
    let mut confirmed = Vec::new();
    let mut caveats = Vec::new();
    for (source, target, channel, detail) in edges {
        if source == target {
            continue;
        }
        if detail.confidence >= floor {
            confirmed.push((source, target, channel));
        } else {
            caveats.push((source, target, channel));
        }
    }
    (confirmed, caveats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn resolved() -> Evidence {
        Evidence::ResolvedSymbol {
            symbol: EntityId::PRIMARY,
        }
    }

    fn dynamic() -> Evidence {
        Evidence::DynamicDispatch { candidate_count: 3 }
    }

    /// `a` calls `b` calls `c`, recorded both ways as a real extractor would.
    fn a_chain() -> InfluenceMatrix {
        let mut m = InfluenceMatrix::new();
        for n in 1..=3 {
            m.declare(id(100), id(n)).expect("declare");
        }
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m.add_symmetric(id(2), id(3), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m
    }

    #[test]
    fn a_file_records_the_symbols_it_declares() {
        let mut m = InfluenceMatrix::new();
        m.declare(id(10), id(1)).expect("declare");
        m.declare(id(10), id(2)).expect("declare");
        assert_eq!(m.symbols_of(id(10)).map(|s| s.len()), Some(2));
        assert_eq!(m.file_of_symbol(id(2)), Some(id(10)));
        assert_eq!(m.symbol_count(), 2);
    }

    #[test]
    fn a_call_is_readable_in_both_directions() {
        let m = a_chain();
        // Stored direction: a calls b.
        assert!(m.objects_on(Channel::Callees, id(1)).contains(2));
        // Propagation direction: a's callers.
        assert!(!m.objects_on(Channel::Callers, id(1)).contains(0));
        assert!(m.subjects_on(Channel::Callers, id(1)).contains(2));
    }

    #[test]
    fn a_self_edge_is_refused() {
        // Containment makes every symbol depend on itself; storing that would put
        // the seed of every traversal inside its own frontier.
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(1), Channel::Dependencies, 1.0, resolved())
            .expect("no-op");
        assert_eq!(m.edge_count(), 0);
        assert!(!m.is_connected(id(1)));
    }

    #[test]
    fn a_sub_floor_edge_does_not_expand_a_frontier() {
        let mut m = InfluenceMatrix::new();
        m.declare(id(100), id(1)).expect("declare");
        m.add_edge(
            id(1),
            id(2),
            Channel::Callees,
            dynamic().base_confidence(),
            dynamic(),
        )
        .expect("edge");

        let reached = m.frontier(
            &RoaringBitmap::from_iter([1u32]),
            &[Channel::Callees],
            FLOOR,
            1,
        );
        assert!(
            reached.is_empty(),
            "a speculative call must not propagate: {reached:?}"
        );
        // Still recorded, so a caller can surface it as a caveat.
        assert_eq!(m.edge_count(), 1);
        assert!(m.detail(id(1), id(2), Channel::Callees).is_some());
    }

    #[test]
    fn a_strong_edge_expands_the_frontier() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        let reached = m.frontier(
            &RoaringBitmap::from_iter([1u32]),
            &[Channel::Callees],
            FLOOR,
            1,
        );
        assert_eq!(reached.len(), 1);
        assert!(reached.contains(2));
    }

    #[test]
    fn a_frontier_excludes_its_own_seeds() {
        // `1` calls `2`, so `Callers` is keyed at the callee: `Callers[2] = {1}`.
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        let seeds = RoaringBitmap::from_iter([1u32]);
        let reached = m.frontier(&seeds, &[Channel::Callees], FLOOR, 2);
        assert!(!reached.contains(1), "the seed is not its own dependent");
        assert!(reached.contains(2));
    }

    #[test]
    fn depth_bounds_the_walk() {
        let m = a_chain();
        let seeds = RoaringBitmap::from_iter([1u32]);
        assert_eq!(m.frontier(&seeds, &[Channel::Callees], FLOOR, 1).len(), 1);
        assert_eq!(m.frontier(&seeds, &[Channel::Callees], FLOOR, 2).len(), 2);
    }

    #[test]
    fn a_zero_depth_walk_reaches_nothing() {
        let m = a_chain();
        let seeds = RoaringBitmap::from_iter([1u32]);
        assert!(m.frontier(&seeds, &[Channel::Callees], FLOOR, 0).is_empty());
    }

    #[test]
    fn a_cycle_terminates() {
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        let seeds = RoaringBitmap::from_iter([1u32]);
        let reached = m.frontier(&seeds, &[Channel::Callees], FLOOR, 8);
        assert_eq!(reached.len(), 1, "only the other node");
    }

    #[test]
    fn an_unchanged_class_walks_no_channels() {
        // The load-bearing property: a reformat expands to nothing.
        let m = a_chain();
        assert!(ChangeClass::Unchanged.channels().is_empty());
        assert!(m
            .frontier_for_files(&[id(100)], ChangeClass::Unchanged, FLOOR, 1)
            .is_empty());
    }

    #[test]
    fn a_body_only_change_expands_to_nothing_even_with_dependents() {
        let m = a_chain();
        let frontier = m.frontier_for_files(&[id(100)], ChangeClass::BodyChange, FLOOR, 1);
        assert!(
            frontier.is_empty(),
            "nothing outside the file can observe a body edit"
        );
    }

    #[test]
    fn a_signature_change_reaches_the_caller() {
        // The asymmetry the channel taxonomy exists for: the edge is stored
        // caller ? callee, and the change travels the other way.
        let mut m = InfluenceMatrix::new();
        m.declare(id(100), id(1)).expect("declare");
        m.declare(id(200), id(2)).expect("declare");
        m.add_symmetric(id(2), id(1), Channel::Callees, 1.0, resolved())
            .expect("edge");

        let reached = m.frontier_for_files(&[id(100)], ChangeClass::InterfaceChange, FLOOR, 1);
        assert!(
            reached.contains(2),
            "`2` calls `1` and binds to its signature"
        );
    }

    #[test]
    fn a_body_change_out_of_another_file_is_not_reached() {
        let mut m = InfluenceMatrix::new();
        m.declare(id(100), id(1)).expect("declare");
        m.declare(id(200), id(2)).expect("declare");
        m.add_symmetric(id(2), id(1), Channel::Callees, 1.0, resolved())
            .expect("edge");
        assert!(m
            .frontier_for_files(&[id(100)], ChangeClass::BodyChange, FLOOR, 1)
            .is_empty());
    }

    #[test]
    fn symbol_reach_is_proportional_to_the_change_not_the_repository() {
        // The complexity claim, as a test. 5,000 files in the index; one changed.
        //
        // `InterfaceChange` walks `Callers` *and* `Callees` (see the reference
        // impact matrix), so the frontier from one symbol is both its caller and
        // its callee — two nodes, not one. What matters is that it is two rather
        // than the 4,999 a full graph walk would touch.
        let mut m = InfluenceMatrix::new();
        for file in 0..5_000u32 {
            for k in 0..10u32 {
                m.declare(id(file), id(file * 10 + k)).expect("declare");
            }
        }
        for file in 0..4_999u32 {
            m.add_symmetric(
                id(file * 10),
                id((file + 1) * 10),
                Channel::Callees,
                1.0,
                resolved(),
            )
            .expect("edge");
        }
        assert_eq!(m.file_count(), 5_000);

        let reached = m.frontier_for_files(&[id(7)], ChangeClass::InterfaceChange, FLOOR, 1);
        assert_eq!(reached.len(), 2, "one caller and one callee: {reached:?}");
        assert!(reached.contains(60), "the caller of 70");
        assert!(reached.contains(80), "the callee of 70");
        assert!(
            reached.len() * 1_000 < m.file_count() as u64,
            "reach must be a rounding error against the repository"
        );
    }

    #[test]
    fn a_multi_hop_walk_stays_small_on_a_deep_chain() {
        let mut m = InfluenceMatrix::new();
        for file in 0..5_000u32 {
            m.declare(id(file), id(file * 10)).expect("declare");
        }
        for file in 0..4_999u32 {
            m.add_symmetric(
                id(file * 10),
                id((file + 1) * 10),
                Channel::Callees,
                1.0,
                resolved(),
            )
            .expect("edge");
        }
        // File 3 holds symbol 30. Three hops reach three nodes in each direction,
        // because the class walks callers and callees. Six, not 4,998.
        let reached = m.frontier_for_files(&[id(3)], ChangeClass::InterfaceChange, FLOOR, 3);
        assert_eq!(reached.len(), 6, "{reached:?}");
        for expected in [0, 10, 20, 40, 50, 60] {
            assert!(
                reached.contains(expected),
                "{expected} missing from {reached:?}"
            );
        }
    }

    #[test]
    fn depth_bounds_the_walk_and_the_bound_is_what_costs() {
        // The property that makes the walk affordable: cost is a function of
        // depth and the frontier, not of the chain. A 5,000-file chain must reach
        // a handful of nodes at depth 1 and barely more at depth 5.
        let mut m = InfluenceMatrix::new();
        for file in 0..5_000u32 {
            m.declare(id(file), id(file * 10)).expect("declare");
        }
        for file in 0..4_999u32 {
            m.add_symmetric(
                id(file * 10),
                id((file + 1) * 10),
                Channel::Callees,
                1.0,
                resolved(),
            )
            .expect("edge");
        }

        let one = m.frontier_for_files(&[id(3)], ChangeClass::InterfaceChange, FLOOR, 1);
        let five = m.frontier_for_files(&[id(3)], ChangeClass::InterfaceChange, FLOOR, 5);
        let fifty = m.frontier_for_files(&[id(3)], ChangeClass::InterfaceChange, FLOOR, 50);

        // The file declares ten symbols, each with a caller and a callee, so one
        // hop already reaches a small set rather than a single node.
        assert!(!one.is_empty(), "one hop must reach something");
        assert!(five.len() > one.len(), "a deeper walk reaches further");
        assert!(fifty.len() > five.len(), "and deeper still");

        // The actual claim. Even an unbounded walk stays a small fraction of the
        // repository, because the frontier is bounded by the seeds' degree rather
        // than by the chain's length: ten seeds of degree two reach tens of
        // nodes, not thousands.
        assert!(
            fifty.len() * 20 < m.file_count() as u64,
            "an unbounded walk touched {} of {} files, which is more than 5%",
            fifty.len(),
            m.file_count()
        );
    }

    #[test]
    fn removing_an_edge_prunes_the_channel() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        assert_eq!(m.channel_edges(Channel::Callees), 1);
        m.remove_edge(id(1), id(2), Channel::Callees);
        assert_eq!(m.channel_edges(Channel::Callees), 0);
        assert_eq!(m.edge_count(), 0);
    }

    #[test]
    fn removing_an_absent_edge_is_not_an_error() {
        let mut m = InfluenceMatrix::new();
        m.remove_edge(id(1), id(2), Channel::Callees);
        assert_eq!(m.edge_count(), 0);
    }

    #[test]
    fn forgetting_a_file_removes_its_membership() {
        let mut m = InfluenceMatrix::new();
        m.declare(id(10), id(1)).expect("declare");
        m.declare(id(10), id(2)).expect("declare");
        m.forget_file(id(10));
        assert!(m.symbols_of(id(10)).is_none());
        assert_eq!(m.symbol_count(), 0);
        assert_eq!(m.file_of_symbol(id(1)), None, "no dangling attribution");
    }

    #[test]
    fn channels_are_independent() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m.add_edge(id(1), id(2), Channel::Dependencies, 1.0, resolved())
            .expect("edge");
        assert_eq!(m.channel_edges(Channel::Callees), 1);
        assert_eq!(m.channel_edges(Channel::Dependencies), 1);
        m.remove_edge(id(1), id(2), Channel::Callees);
        assert_eq!(m.channel_edges(Channel::Callees), 0);
        assert_eq!(
            m.channel_edges(Channel::Dependencies),
            1,
            "the other channel is untouched"
        );
    }

    #[test]
    fn an_oversized_id_is_refused_rather_than_truncated() {
        // Truncating would alias a corrupt id onto a live entity.
        let mut m = InfluenceMatrix::new();
        assert!(m.declare(EntityId::new(2, 5), id(1)).is_err());
        assert!(m
            .add_edge(
                EntityId::new(2, 5),
                id(1),
                Channel::Callees,
                1.0,
                resolved()
            )
            .is_err());
    }

    #[test]
    fn partitioning_splits_fact_from_caveat() {
        let confirmed_detail = EdgeDetail {
            confidence: 1.0,
            evidence: resolved(),
        };
        let caveat_detail = EdgeDetail {
            confidence: 0.35,
            evidence: dynamic(),
        };
        let entries = vec![
            (id(1), id(2), Channel::Callees, &confirmed_detail),
            (id(1), id(3), Channel::Callees, &caveat_detail),
            (id(4), id(4), Channel::Callees, &confirmed_detail),
        ];
        let (confirmed, caveats) = partition_by_confidence(entries.into_iter(), FLOOR);
        assert_eq!(confirmed.len(), 1, "the self-edge is dropped");
        assert_eq!(caveats.len(), 1);
    }

    #[test]
    fn resident_cost_grows_with_the_data() {
        // Approximate, but monotonic - the budget consults it.
        let mut m = InfluenceMatrix::new();
        let empty = m.approx_bytes();
        m.declare(id(1), id(1)).expect("declare");
        let one_file = m.approx_bytes();
        assert!(one_file > empty);
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        assert!(m.approx_bytes() > one_file);
    }

    #[test]
    fn calling_and_being_called_are_different_questions() {
        let m = a_chain();
        assert!(m.calls(id(1)), "`a` calls something");
        assert!(!m.is_called(id(1)), "nothing calls `a`");
        assert!(!m.calls(id(3)), "`c` calls nothing");
        assert!(m.is_called(id(3)), "`c` is called by something");
    }

    #[test]
    fn an_isolated_symbol_is_not_connected() {
        let mut m = InfluenceMatrix::new();
        m.declare(id(100), id(9)).expect("declare");
        assert!(!m.is_connected(id(9)));
        assert!(!m.calls(id(9)));
        assert!(!m.is_called(id(9)));
    }

    #[test]
    fn a_connected_symbol_reports_connected_in_either_direction() {
        let m = a_chain();
        assert!(m.is_connected(id(1)), "a caller has an outgoing edge");
        assert!(m.is_connected(id(3)), "a callee has an incoming edge");
        assert!(m.is_connected(id(2)), "a middle node has both");
    }

    #[test]
    fn an_id_outside_the_key_space_is_not_connected() {
        let m = a_chain();
        assert!(!m.is_connected(EntityId::new(2, 5)));
    }

    #[test]
    fn edges_from_reports_the_propagation_direction() {
        // A context's relationship list has to name the caller, not the callee,
        // or the agent is told a change reaches the function it calls.
        let m = a_chain();
        let edges = m.edges_from(id(1), Channel::Callers);
        assert_eq!(edges.len(), 1);
        let (source, target, _) = edges[0];
        assert_eq!(source, id(2), "the caller is the subject");
        assert_eq!(target, id(1), "the changed symbol is the object");
    }

    #[test]
    fn edges_from_on_a_forward_channel_is_a_single_set_read() {
        let m = a_chain();
        let edges = m.edges_from(id(1), Channel::Callees);
        assert_eq!(edges.len(), 1);
        assert_eq!((edges[0].0, edges[0].1), (id(1), id(2)));
    }

    #[test]
    fn a_renamed_file_keeps_its_symbols_so_the_frontier_survives_the_move() {
        // Identity is the id. A rename that re-attributed the symbols would
        // silently drop them from the matrix, and the next change to that file
        // would reach nobody.
        let mut m = InfluenceMatrix::new();
        m.declare(id(1), id(10)).expect("declare");
        m.add_symmetric(id(20), id(10), Channel::Callees, 1.0, resolved())
            .expect("edge");

        // The move: same ids, different file.
        let mut moved = InfluenceMatrix::new();
        moved.declare(id(2), id(10)).expect("declare");
        moved
            .add_symmetric(id(20), id(10), Channel::Callees, 1.0, resolved())
            .expect("edge");

        let before = m.frontier_for_files(&[id(1)], ChangeClass::InterfaceChange, FLOOR, 1);
        let after = moved.frontier_for_files(&[id(2)], ChangeClass::InterfaceChange, FLOOR, 1);
        assert_eq!(before, after, "the caller is reachable either way");
    }

    #[test]
    fn an_id_outside_the_key_space_yields_nothing_rather_than_a_wrong_answer() {
        let m = a_chain();
        let wide = EntityId::new(2, 5);
        assert!(m.objects_on(Channel::Callees, wide).is_empty());
        assert!(m.subjects_on(Channel::Callees, wide).is_empty());
        assert!(m.symbols_of(wide).is_none());
        assert_eq!(m.file_of_symbol(wide), None);
        assert!(!m.is_connected(wide));
        assert!(!m.calls(wide));
        assert!(!m.is_called(wide));
        assert!(m.edges_from(wide, Channel::Callees).is_empty());
    }

    // -- propagation direction ------------------------------------------------

    #[test]
    fn a_reverse_named_channel_still_reads_forwards() {
        // `1` calls `2`, so `2` is the callee. `Callers` stores the callee as
        // subject and its callers as objects — which makes "who is affected by
        // changing `2`" a *forward* read. Reading it backwards returns nothing, and
        // a frontier that reaches nothing reports "nothing is affected".
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");

        let callers = m.propagating_neighbours(Channel::Callers, id(2));
        assert!(callers.contains(1), "the caller of 2 is reachable from 2");
        assert!(
            m.propagating_neighbours(Channel::Callers, id(1)).is_empty(),
            "and 1 reaches no caller, because nothing calls it"
        );
    }

    #[test]
    fn a_forward_channel_reads_forwards_too() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");

        assert!(m
            .propagating_neighbours(Channel::Callees, id(1))
            .contains(2));
        assert!(m.propagating_neighbours(Channel::Callees, id(2)).is_empty());
    }

    #[test]
    fn a_whole_chain_is_reachable_one_propagating_hop_at_a_time() {
        // `1` calls `2` calls `3`. The walk starts at the deepest callee and asks,
        // each hop, "what is affected by changing this" — which is `Callers`.
        let m = a_chain();
        let mut reached = RoaringBitmap::new();
        let mut layer = RoaringBitmap::new();
        layer.insert(3);

        for _ in 0..2 {
            let mut next = RoaringBitmap::new();
            for node in layer.iter() {
                next |= m.propagating_neighbours(Channel::Callers, EntityId::from_raw(node as u64));
            }
            next -= &reached;
            reached |= &next;
            layer = next;
        }
        // 3 -> 2 -> 1: the direct caller, and the caller of the caller.
        assert!(reached.contains(2), "the direct caller is reached");
        assert!(reached.contains(1), "and the caller of the caller");
    }

    #[test]
    fn a_symbol_with_no_relationships_propagates_nowhere() {
        let m = a_chain();
        for channel in Channel::ALL {
            assert!(m.propagating_neighbours(channel, id(99)).is_empty());
        }
    }

    #[test]
    fn confidence_is_read_in_the_direction_the_edge_was_stored() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callers, 0.75, resolved())
            .expect("edge");

        assert_eq!(m.confidence_of(id(1), id(2), Channel::Callers), Some(0.75));
        // The same pair on another channel was never recorded, and reporting a
        // number for it would invent a relationship.
        assert_eq!(m.confidence_of(id(1), id(2), Channel::Callees), None);
    }
}
