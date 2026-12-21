//! Community detection: which symbols are one thing together.
//!
//! ## Why this exists
//!
//! Every other grouping question in VANTA has a *declaration* behind it. A file
//! declares its symbols; a channel records one observed edge; `DirectIndex`
//! resolves a name. Those answers are checkable, and a wrong one is caught by a
//! test that knows the truth. "This parser, the test that covers it, and the
//! type they both mention belong together" has no declaration anywhere, so it
//! has to be derived — and a derived answer that moves between two runs of the
//! same content is *worse* than no answer at all. An agent that remembered a
//! grouping from one save would find it gone in the next, and would have to
//! re-derive it, and would not notice that the two derivations disagreed.
//!
//! So determinism is the feature. Not a refinement of it.
//!
//! ## Why that rules out the usual implementation
//!
//! Reference Louvain implementations shuffle the vertex order, precisely so the
//! result is not an artifact of id assignment. That is the right call for a
//! paper and the wrong one for a persistent index: the ids here are handed out
//! by [`EntityAllocator`] in extraction order, which depends on which files
//! were read first, so a shuffled order makes the communities a function of
//! filesystem traversal. There is no `rand` in this module and there is no
//! "close enough" gain threshold that could smuggle it back in. Every decision
//! is driven by a sorted id, which is why
//! `the_result_does_not_depend_on_the_order_nodes_are_supplied_in` is a test
//! and not an aspiration.
//!
//! ## The graph
//!
//! Nodes are the caller's entity set, not the matrix's. The matrix knows every
//! edge it holds; it does not know which entities are in scope for a given
//! question, and a community that could not name all of its members is not
//! usable in a context package. A symbol with edges but absent from the node
//! set is therefore not clustered, and a node with no edges at all is clustered
//! as itself — dropping it would break the one invariant a caller relies on,
//! that every node it passed in comes back with a community.
//!
//! Edges are read *forwards* only: [`InfluenceMatrix::objects_on`] across all of
//! [`Channel::ALL`], never [`InfluenceMatrix::subjects_on`]. The subject-side
//! read is a linear scan of a whole channel, per node, so using it would make
//! clustering cost the index instead of the frontier. It is not needed, because
//! the store keeps both directions of a relationship (`add_symmetric` writes the
//! pair under a channel and under that channel's inverse), so a forward read
//! from either endpoint finds the other. The deliberate exception is a
//! one-directional edge recorded with bare `add_edge` — there the *asymmetry is
//! the answer*, since such an edge exists to answer a propagation question that
//! an undirected view would flatten, and it is better for clustering to see
//! half the relationship than to pretend it is symmetric.
//!
//! ## What is unweighted, and why
//!
//! Two symbols related by three channels are one edge, not three. Weighting by
//! relationship count would make modularity a measure of how many kinds of
//! relationship two symbols have, which is a statement about the extractors'
//! coverage rather than about the code, and would make the answer change when a
//! new channel is added to the taxonomy. Contraction *does* accumulate weights,
//! but only because at that level a weight is literally "how many edges were
//! absorbed", not "how important".
//!
//! ## On the modularity criterion
//!
//! The greedy pass here maximises the actual ?Q of a move, which has two terms:
//! the edges a node brings into a community, and the community's total degree.
//! Dropping the second term — the obvious simplification, and the one the
//! hand-ported predecessor took — turns the algorithm into "join whichever
//! neighbour community has the most edges to you", which is not a modularity
//! objective at all. It has a visible failure: an isolated node has zero edges
//! into every candidate, so every candidate ties, and it leaves its own
//! community for whichever one sorts first. A disconnected graph then does not
//! give one community per component. See
//! `an_isolated_symbol_is_its_own_community`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use vanta_core::{Channel, EntityId};

use crate::influence::InfluenceMatrix;

/// A community, named by a dense ordinal rather than by its first member.
///
/// The ordinal is *not* stable across rebuilds — a symbol joining a community
/// can renumber everything after it — so it must never be persisted or shown to
/// a user as an identity. It is a handle for this run, and its virtue is that it
/// is cheap: one `u32` per member, no allocation, no string, and a `BTreeMap`
/// key that sorts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommunityId(u32);

impl CommunityId {
    /// The dense ordinal.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Reclaim a dense ordinal, for a partition that was written down and is
    /// being read back.
    ///
    /// The inverse of [`CommunityId::raw`], and public for the same reason that
    /// function is: a caller that persists a partition has to be able to put the
    /// ordinals back, and a constructor it cannot reach would force it to keep its
    /// own copy of the numbering.
    pub const fn from_raw(raw: u32) -> Self {
        CommunityId(raw)
    }
}

impl fmt::Display for CommunityId {
    /// Spelled `c0`, `c1`, … to match what the previous subsystem emitted, so a
    /// caller that wrote either to a log or a snapshot can still read it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "c{}", self.0)
    }
}

/// Which community each node belongs to.
///
/// A `BTreeMap` rather than a `HashMap` on purpose: iteration order is then
/// node order for free, so "the same input gives the same output" does not
/// depend on every future reader remembering to sort. Two runs produce equal
/// maps, which is what makes the determinism tests a plain `==`.
pub type Communities = BTreeMap<EntityId, CommunityId>;

/// Fraction of the graph a single community may cover before it is re-clustered.
pub const MAX_COMMUNITY_FRACTION: f64 = 0.25;

/// Floor on the oversized threshold.
///
/// Without it the rule is pathological on small graphs: 25% of a four-node
/// graph is one node, so every community would be "oversized" and a two-node
/// edge would be declared a community in need of splitting.
pub const MIN_SPLIT_SIZE: usize = 10;

/// Local-moving sweeps per level before giving up on convergence.
///
/// Not a correctness bound: every accepted move raises Q, so a sweep sequence
/// climbs and must stop. It is here because "must stop" is a theorem about
/// float arithmetic that a reader should not have to take on trust, and because
/// a partition that shrinks by one node per sweep would otherwise take
/// thousands of rounds to be recognised as stuck.
const MAX_SWEEPS: usize = 32;

/// Contraction levels.
///
/// Not the termination bound — every projection strictly shrinks the graph, so
/// the loop cannot run away on its own. It is a backstop against a partition
/// that shrinks by one node per level, which is legal and useless.
const MAX_LEVELS: usize = 12;

/// Gains below this are treated as no gain.
///
/// Its only job is to stop float jitter from re-triggering a move that buys
/// nothing, which would make the sweep loop oscillate. It is far below any gain
/// that is real at the graph sizes clustering is asked about.
const GAIN_EPS: f64 = 1e-12;

/// Cluster the nodes reachable in `nodes` from the relationships in `graph`.
///
/// Multi-level Louvain: local moving, contract, repeat, while modularity is
/// still moving. Returns every node it was given, including the ones with no
/// edges at all.
///
/// Community ids are assigned largest-first, ties broken by the lowest member
/// id, so `c0` is the biggest group in every run and two runs of the same
/// content produce equal maps. See the module docs for why that ordering is
/// part of the contract rather than a cosmetic choice.
pub fn louvain(graph: &InfluenceMatrix, nodes: &[EntityId]) -> Communities {
    let (labels, ids) = cluster(Graph::build(graph, nodes));
    labels
        .into_iter()
        .zip(ids)
        .map(|(label, id)| (id, CommunityId(label)))
        .collect()
}

/// Re-cluster the communities that got too big, in place.
///
/// "Too big" is [`MAX_COMMUNITY_FRACTION`] of the graph, floored at
/// [`MIN_SPLIT_SIZE`]. An oversized community is re-clustered on its own induced
/// subgraph and the result is kept; a community that comes back as one piece is
/// left exactly as it was, because there is nothing to split it into and
/// inventing a division would be a worse answer than an oversized one.
///
/// Returns `(community, the communities that replaced it)` for each split, so a
/// caller can log or re-examine them. Ascending by community id, and each
/// replacement list is in the same canonical order [`louvain`] would have used.
///
/// The re-run is a genuinely different computation, and it is worth being
/// precise about when it can differ — because the answer is *never*.
///
/// A community is re-clustered from scratch on its own edges. If none of its
/// members has an edge leaving it, the re-run is the same algorithm on the same
/// subgraph in the same relative order, and it reproduces the original grouping
/// exactly: no split is possible, and none is reported. The fixture in
/// `an_oversized_community_is_split` is open on purpose — a node reaches out of
/// the community and is what held it together in the first place — and that is
/// the only shape where a split can be real. The predecessor's version of this
/// function reported a split for *every* oversized community and never changed a
/// single assignment, so "it returned a split" there meant nothing at all.
pub fn split_oversized(
    communities: &mut Communities,
    graph: &InfluenceMatrix,
    nodes: &[EntityId],
) -> Vec<(CommunityId, Vec<CommunityId>)> {
    let level = Graph::build(graph, nodes);
    let threshold = split_threshold(level.nodes.len());
    let mut next: u32 = communities
        .values()
        .copied()
        .max()
        .map_or(0, |highest| highest.raw().saturating_add(1));
    let mut splits = Vec::new();

    // `members` yields ascending groups, so the ids handed out below are a
    // function of the input and not of the iteration.
    for (community, group) in members(communities) {
        if group.len() < threshold {
            continue;
        }
        let local: Vec<u32> = group.iter().flat_map(|id| level.index_of(*id)).collect();
        if local.len() < threshold {
            continue;
        }
        let labels = cluster(level.induced(&local)).0;
        let pieces = labels.iter().copied().max().map_or(0, |m| m as usize + 1);
        if pieces < 2 {
            continue;
        }
        let mut assigned: BTreeMap<u32, CommunityId> = BTreeMap::new();
        for (node_index, label) in local.iter().zip(&labels) {
            let fresh = *assigned.entry(*label).or_insert_with(|| {
                let fresh = CommunityId(next);
                next = next.saturating_add(1);
                fresh
            });
            communities.insert(level.nodes[*node_index as usize], fresh);
        }
        splits.push((community, assigned.into_values().collect()));
    }
    splits
}

/// Fraction of a community's members that are also adjacent to each other.
///
/// The honest answer to "is this group one thing or a bag?", in `[0, 1]`. It is
/// a *diagnostic*, not a splitter: the reference implementation's doc comment
/// promised cohesion-driven re-splitting and never wrote it, and inventing a
/// threshold here would be inventing policy. A caller that wants one reads this
/// and decides — and the natural use is exactly the adjacency a caller of
/// [`split_oversized`] has anyway: a context package built from a group scoring
/// 0.1 is describing a directory, not a subsystem.
///
/// Pairs are counted once per *unordered* pair regardless of how many channels
/// record them or which direction they are stored in. Counting ordered pairs
/// instead — the predecessor's approach — scores a two-symbol community that has
/// one relationship, stored both ways, at 2.0, and a "cohesion" that can exceed
/// its own maximum is not a score. Members are de-duplicated before the
/// denominator is computed, for the same reason: a repeated member would
/// otherwise inflate the maximum possible.
pub fn cohesion_score(graph: &InfluenceMatrix, community: &[EntityId]) -> f64 {
    let mut roster: Vec<u64> = community.iter().map(|id| id.raw()).collect();
    roster.sort_unstable();
    roster.dedup();
    let count = roster.len();
    if count < 2 {
        return 0.0;
    }
    let inside: HashSet<u64> = roster.iter().copied().collect();
    let mut pairs: HashSet<(u64, u64)> = HashSet::new();
    for &subject in &roster {
        for channel in Channel::ALL {
            for object in graph.objects_on(channel, EntityId::from_raw(subject)) {
                let object = object as u64;
                if object == subject || !inside.contains(&object) {
                    continue;
                }
                pairs.insert(if subject < object {
                    (subject, object)
                } else {
                    (object, subject)
                });
            }
        }
    }
    let max = count * (count - 1) / 2;
    pairs.len() as f64 / max as f64
}

/// The member of each community that should stand for it.
///
/// A community of 400 symbols has no name, and the one it does have should be
/// something a reader recognises. The best candidate is the member with the
/// highest degree — the symbol the rest of the graph actually routes through,
/// which for a test-and-implementation pair is the implementation, not the test
/// or the shared type. Ties go to the lowest id, so a group of symbols that all
/// participate equally is named by the same one every time.
///
/// VANTA has no display strings at this layer — a symbol is an [`EntityId`]
/// until [`crate::direct`] resolves it — so this returns the representative and
/// the caller renders it. Returning a name here would mean reading
/// `DirectIndex`, which is a different index with a different failure story, and
/// a label that silently disappeared when a name was unresolved would be worse
/// than an id.
pub fn label_communities(
    graph: &InfluenceMatrix,
    communities: &Communities,
) -> BTreeMap<CommunityId, EntityId> {
    let level = Graph::build(graph, &communities.keys().copied().collect::<Vec<_>>());
    let mut labels = BTreeMap::new();
    for (community, group) in members(communities) {
        // A node the graph does not hold has no degree, which is the honest
        // answer for a map that was hand-assembled rather than computed.
        let degree = |id: EntityId| level.index_of(id).map_or(0.0, |i| level.degree_of(i));
        // An explicit fold, not `max_by`. `max_by` skips a comparison once one
        // has come back `Less`, so with a tiebreak in the comparator its result
        // depends on where the first `Less` happened to land — which makes the
        // name of a group depend on the order the members arrived in.
        let mut representative: Option<EntityId> = None;
        for &id in &group {
            let better = match representative {
                None => true,
                Some(held) => {
                    degree(id) > degree(held) || (degree(id) == degree(held) && id < held)
                }
            };
            if better {
                representative = Some(id);
            }
        }
        if let Some(representative) = representative {
            labels.insert(community, representative);
        }
    }
    labels
}

/// Group a community map by community, members ascending.
///
/// The one place that knows the "group by community" idiom, so `split_oversized`
/// and `label_communities` cannot disagree about what a community is.
pub fn members(communities: &Communities) -> BTreeMap<CommunityId, Vec<EntityId>> {
    let mut grouped: BTreeMap<CommunityId, Vec<EntityId>> = BTreeMap::new();
    for (id, community) in communities {
        grouped.entry(*community).or_default().push(*id);
    }
    grouped
}

/// The size above which a community counts as oversized.
fn split_threshold(total: usize) -> usize {
    ((total as f64 * MAX_COMMUNITY_FRACTION) as usize).max(MIN_SPLIT_SIZE)
}

/// The whole multi-level loop: local moving, contract, repeat.
///
/// Takes an already-built graph and returns a canonical label per node, with the
/// node list it was given. `louvain` zips the two into a [`Communities`];
/// `split_oversized` reuses the labels directly on an induced subgraph, which is
/// why this is factored out rather than reached through `louvain` and its map.
fn cluster(start: Graph) -> (Vec<u32>, Vec<EntityId>) {
    let ids = start.nodes.clone();
    if ids.is_empty() {
        return (Vec::new(), ids);
    }
    let mut current = start;
    let mut labels: Vec<u32> = (0..current.nodes.len() as u32).collect();
    for _ in 0..MAX_LEVELS {
        if current.nodes.len() < 2 {
            break;
        }
        let (assignment, moved) = local_moving(&current);
        let canonical = canonical_labels(&assignment);
        for label in labels.iter_mut() {
            // Two hops, not one: `*label` names a node of the *previous* level —
            // `project` numbers the contracted graph in canonical order — so it
            // has to be resolved through this level's raw assignment before the
            // canonical label can be read. Composing just the labels is an
            // off-by-one-level that only shows up once a level actually
            // contracts, and it corrupts the answer silently.
            *label = canonical[assignment[*label as usize] as usize];
        }
        if !moved {
            break;
        }
        // A partition that merged nothing cannot shrink the graph, so there is
        // nothing to gain from another level.
        match project(&current, &assignment) {
            Some(contracted) => current = contracted,
            None => break,
        }
    }
    (labels, ids)
}

/// One level: move every node into the community that gains the most modularity,
/// sweeping until a whole sweep moves nothing.
///
/// A move's ΔQ is `edges_brought_in / 2W − (community degree × node degree) /
/// 2W²`. The first term is the greedy part and the second is what makes the
/// result a modularity optimum rather than a hairball: joining a big community
/// is penalised by that community's size even when it is adjacent, which is the
/// only reason two dense groups joined by a single call stay apart.
fn local_moving(level: &Graph) -> (Vec<u32>, bool) {
    let count = level.nodes.len();
    let identity: Vec<u32> = (0..count as u32).collect();
    let degrees: Vec<f64> = (0..count).map(|i| level.degree_of(i as u32)).collect();
    let twice_weight: f64 = degrees.iter().sum();
    // No edges anywhere: every gain is 0/0, and there is no community to gain
    // from, so the only answer is one community per node.
    if count < 2 || twice_weight <= 0.0 {
        return (identity, false);
    }
    let scale = twice_weight * twice_weight;
    let mut community = identity;
    let mut community_degree = degrees.clone();
    let mut moved_any = false;

    for _ in 0..MAX_SWEEPS {
        let mut moved_this_sweep = false;
        for node in 0..count {
            let degree = degrees[node];
            let own = community[node];
            // Candidate communities are the node's own and its neighbours'. They
            // are collected in ascending community order so the "keep the
            // incumbent on a tie" rule below is really "keep the lowest
            // community id on a tie" — a rule that survives renumbering.
            let mut raw: Vec<(u32, f64)> = level.adj[node]
                .iter()
                .map(|&(neighbour, weight)| (community[neighbour as usize], weight))
                .collect();
            raw.sort_unstable_by_key(|entry| entry.0);
            let mut candidates: Vec<(u32, f64)> = Vec::with_capacity(raw.len());
            for (id, weight) in raw {
                match candidates.last_mut() {
                    Some(last) if last.0 == id => last.1 += weight,
                    _ => candidates.push((id, weight)),
                }
            }

            let mut best = own;
            let mut best_gain = 0.0;
            let own_weight = candidates
                .iter()
                .find(|(id, _)| *id == own)
                .map_or(0.0, |(_, weight)| *weight);
            let own_degree = community_degree[own as usize];
            for (id, weight) in candidates {
                if id == own {
                    continue;
                }
                // Three terms, and each one is load-bearing.
                //
                // * `weight - own_weight` — the edges gained inside minus the
                //   edges left behind. Both halves matter: a node carrying half
                //   its weight into the new community has not gained it.
                // * `degree * (size_gap)` — the expected term, and the reason
                //   two dense groups joined by a single call stay apart. The gap
                //   is measured against the node's *own* community, because
                //   without that subtraction the node is charged for the size of
                //   the place it already is, so every community that has grown
                //   past it looks like an improvement. That mistake does not
                //   merely pick worse communities: it breaks monotonicity, since
                //   Q no longer rises with every accepted move, and a sweep that
                //   does not climb cannot converge. It fragments a clique into
                //   singletons and never stops trying.
                // * `degree²` — the node's own weight is counted twice while it
                //   is in flight. Constant across destinations, so it decides
                //   nothing about *which* community wins, and everything about
                //   whether moving beats not moving.
                let gain = ((weight - own_weight) * twice_weight
                    - degree * (community_degree[id as usize] - own_degree)
                    - degree * degree)
                    / scale;
                // Strictly greater, so among equal gains the first — the lowest
                // community id — wins and the choice never depends on the order
                // the candidates were produced in.
                if gain > best_gain + GAIN_EPS {
                    best_gain = gain;
                    best = id;
                }
            }
            if best != own {
                community_degree[own as usize] -= degree;
                community_degree[best as usize] += degree;
                community[node] = best;
                moved_this_sweep = true;
            }
        }
        moved_any |= moved_this_sweep;
        if !moved_this_sweep {
            break;
        }
    }
    (community, moved_any)
}

/// Renumber a partition into the canonical order: largest first, then lowest
/// member id.
///
/// The input partition's ids are arbitrary — they are whatever the sweep
/// happened to mint — so the output would otherwise depend on them. Sorting by
/// size alone is not enough either: equal-sized groups are common (two file
/// pairs, four unrelated symbols) and some canonical tiebreak is required, and
/// "smallest member" is the only one that does not mention the input.
fn canonical_labels(assignment: &[u32]) -> Vec<u32> {
    let groups = assignment
        .iter()
        .copied()
        .max()
        .map_or(0, |m| m as usize + 1);
    let mut size = vec![0usize; groups];
    // `Graph::nodes` is ascending, so the lowest index is the lowest id.
    let mut first = vec![u32::MAX; groups];
    for (node, &id) in assignment.iter().enumerate() {
        size[id as usize] += 1;
        first[id as usize] = first[id as usize].min(node as u32);
    }
    // Occupied groups only. Moving is allowed to empty a community, and an empty
    // one has no lowest member to order by and no node to contract into — giving
    // it a label anyway would index off the end of the next graph. The result is
    // still dense over the groups that are left.
    let mut order: Vec<u32> = (0..groups as u32)
        .filter(|&id| size[id as usize] > 0)
        .collect();
    order.sort_unstable_by(|a, b| {
        size[*b as usize]
            .cmp(&size[*a as usize])
            .then_with(|| first[*a as usize].cmp(&first[*b as usize]))
    });
    let mut labels = vec![u32::MAX; groups];
    for (rank, &id) in order.iter().enumerate() {
        labels[id as usize] = rank as u32;
    }
    labels
}

/// Contract a partition into a graph whose nodes are its communities.
///
/// Weights are summed rather than dropped, because at this level a weight is
/// literally the number of original edges that were absorbed. Internal edges
/// disappear: they are what the community is for, and keeping them would make
/// the next level re-derive the partition it just made.
///
/// `None` when the partition merged nothing, which is the signal that another
/// level cannot make progress.
fn project(level: &Graph, assignment: &[u32]) -> Option<Graph> {
    let labels = canonical_labels(assignment);
    let groups = labels.iter().copied().max().map_or(0, |m| m as usize + 1);
    if groups >= level.nodes.len() {
        return None;
    }
    let mut first = vec![u32::MAX; groups];
    for (node, &raw) in assignment.iter().enumerate() {
        let label = labels[raw as usize] as usize;
        first[label] = first[label].min(node as u32);
    }
    let mut weights: HashMap<(u32, u32), f64> = HashMap::new();
    for (node, edges) in level.adj.iter().enumerate() {
        let from = labels[assignment[node] as usize];
        for &(neighbour, weight) in edges {
            // The adjacency is symmetric, so every undirected bundle is listed
            // twice. Counting both would double every inter-group weight while
            // the node degrees stayed right, and the two halves of the
            // modularity formula would then disagree about how much weight the
            // graph has — which shows up as communities that should merge not
            // merging.
            if neighbour as usize <= node {
                continue;
            }
            let to = labels[assignment[neighbour as usize] as usize];
            if from == to {
                continue;
            }
            let pair = if from < to { (from, to) } else { (to, from) };
            *weights.entry(pair).or_insert(0.0) += weight;
        }
    }
    let mut adj: Vec<Vec<(u32, f64)>> = vec![Vec::new(); groups];
    for ((a, b), weight) in weights {
        adj[a as usize].push((b, weight));
        adj[b as usize].push((a, weight));
    }
    for edges in adj.iter_mut() {
        edges.sort_unstable_by_key(|edge| edge.0);
    }
    Some(Graph {
        nodes: first
            .iter()
            .map(|&node| level.nodes[node as usize])
            .collect(),
        adj,
    })
}

/// One level of the undirected view, in dense node-index form.
///
/// Dense indices are the whole reason this module has no hash map in its hot
/// path: community assignment is a `Vec` lookup, and the graph is built once per
/// level rather than re-derived per node.
struct Graph {
    /// Dense index to entity id, strictly ascending.
    nodes: Vec<EntityId>,
    /// Dense index to its neighbours, ascending, with the weight of the bundle
    /// between them. Always 1.0 for an uncontracted graph.
    adj: Vec<Vec<(u32, f64)>>,
}

impl Graph {
    /// The undirected view of `nodes`, read forward off the matrix.
    ///
    /// A node whose id does not narrow to the matrix's key space gets no
    /// neighbours, because no edge in the matrix can name it. It is still a node
    /// here, which is the point: it gets a community, and the caller's node set
    /// comes back whole.
    fn build(graph: &InfluenceMatrix, nodes: &[EntityId]) -> Self {
        let mut ordered: Vec<EntityId> = nodes.to_vec();
        // Sorting and de-duplicating here is the entire insertion-order
        // guarantee. Everything downstream is a function of this vector.
        ordered.sort_unstable();
        ordered.dedup();
        let index: HashMap<u64, u32> = ordered
            .iter()
            .enumerate()
            .map(|(i, id)| (id.raw(), i as u32))
            .collect();
        let mut adj: Vec<Vec<(u32, f64)>> = Vec::with_capacity(ordered.len());
        for (i, &subject) in ordered.iter().enumerate() {
            let mut neighbours: Vec<u32> = Vec::new();
            for channel in Channel::ALL {
                for object in graph.objects_on(channel, subject) {
                    let object = EntityId::from_raw(object as u64);
                    if let Some(&j) = index.get(&object.raw()) {
                        if j as usize != i {
                            neighbours.push(j);
                        }
                    }
                }
            }
            // A relationship recorded on three channels is one neighbour, and a
            // pair recorded both ways is one neighbour. De-duplicating is what
            // keeps the graph unweighted, and therefore what keeps a new channel
            // from silently re-partitioning everything.
            neighbours.sort_unstable();
            neighbours.dedup();
            adj.push(neighbours.into_iter().map(|j| (j, 1.0)).collect());
        }
        Graph {
            nodes: ordered,
            adj,
        }
    }

    /// The sub-graph on `members`, whose node indices must be ascending.
    ///
    /// Ascending is what keeps the result's neighbour lists sorted without a
    /// second pass: the parent's lists are sorted by parent index, and a
    /// monotonically increasing map to local indices preserves that.
    fn induced(&self, members: &[u32]) -> Graph {
        let local: HashMap<u32, u32> = members
            .iter()
            .enumerate()
            .map(|(i, &node)| (node, i as u32))
            .collect();
        let adj = members
            .iter()
            .map(|&node| {
                self.adj[node as usize]
                    .iter()
                    .filter_map(|&(neighbour, weight)| {
                        local.get(&neighbour).map(|&here| (here, weight))
                    })
                    .collect()
            })
            .collect();
        Graph {
            nodes: members
                .iter()
                .map(|&node| self.nodes[node as usize])
                .collect(),
            adj,
        }
    }

    /// The dense index of an entity, if it is in this graph.
    ///
    /// A binary search, so `split_oversized` must feed it an ascending slice —
    /// which it does, because the ids come out of a `BTreeMap`.
    fn index_of(&self, id: EntityId) -> Option<u32> {
        self.nodes
            .binary_search(&id)
            .ok()
            .map(|position| position as u32)
    }

    /// Total edge weight at a node. Zero for an isolated or absorbed node, which
    /// is exactly the case where the gain formula must not divide by anything.
    fn degree_of(&self, node: u32) -> f64 {
        self.adj[node as usize]
            .iter()
            .map(|&(_, weight)| weight)
            .sum()
    }
}

/// Merge communities smaller than `min_size` into their strongest neighbour.
///
/// Louvain optimises modularity, and modularity has a resolution limit: on a
/// sparse call graph it happily returns thousands of one- and two-symbol
/// clusters. That is a valid partition and a useless answer - an agent asking
/// "what are the modules" gets 3,732 names. This pass keeps the large
/// communities and attaches each small one to the community it shares the most
/// edges with, so the reported partition is coarse enough to name.
///
/// A small community with no neighbour is left alone: there is nothing to
/// attach it to, and inventing an edge would be a different lie.
pub fn coalesce_small(
    graph: &InfluenceMatrix,
    communities: Communities,
    min_size: usize,
) -> Communities {
    let mut sizes: HashMap<CommunityId, usize> = HashMap::new();
    for community in communities.values() {
        *sizes.entry(*community).or_default() += 1;
    }

    // Smallest first: a merged community grows, which can make a later
    // community's strongest neighbour a better target.
    let mut order: Vec<(usize, CommunityId)> = sizes
        .iter()
        .map(|(community, size)| (*size, *community))
        .collect();
    order.sort_unstable();

    let mut remap: HashMap<CommunityId, CommunityId> = HashMap::new();
    for (size, community) in order {
        if size >= min_size {
            continue;
        }
        let members: Vec<EntityId> = communities
            .iter()
            .filter(|(_, c)| **c == community)
            .map(|(id, _)| *id)
            .collect();
        let mut votes: HashMap<CommunityId, usize> = HashMap::new();
        for member in members {
            for channel in Channel::ALL {
                for neighbour in graph
                    .objects_on(channel, member)
                    .iter()
                    .chain(graph.subjects_on(channel, member).iter())
                {
                    let neighbour = EntityId::from_raw(neighbour as u64);
                    if let Some(other) = communities.get(&neighbour) {
                        if *other != community {
                            *votes.entry(*other).or_default() += 1;
                        }
                    }
                }
            }
        }
        // Deterministic tiebreak: most shared edges, then the lower id.
        let target = votes
            .into_iter()
            .max_by_key(|(candidate, count)| (*count, std::cmp::Reverse(candidate.raw())))
            .map(|(candidate, _)| resolve_remap(&remap, candidate));
        if let Some(target) = target {
            remap.insert(community, target);
        }
    }

    communities
        .into_iter()
        .map(|(id, community)| (id, resolve_remap(&remap, community)))
        .collect()
}

fn resolve_remap(remap: &HashMap<CommunityId, CommunityId>, from: CommunityId) -> CommunityId {
    let mut current = from;
    for _ in 0..16 {
        match remap.get(&current) {
            Some(next) if *next != current => current = *next,
            _ => break,
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::Evidence;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn ids(range: std::ops::Range<u32>) -> Vec<EntityId> {
        range.map(id).collect()
    }

    /// The inclusive form, for fixtures that name their node count.
    fn ids_inclusive(range: std::ops::RangeInclusive<u32>) -> Vec<EntityId> {
        range.map(id).collect()
    }

    fn evidence() -> Evidence {
        Evidence::ResolvedSymbol {
            symbol: EntityId::PRIMARY,
        }
    }

    /// Relationships recorded the way an extractor records them: both ways.
    fn undirected(pairs: &[(u32, u32)]) -> InfluenceMatrix {
        let mut m = InfluenceMatrix::new();
        for &(a, b) in pairs {
            m.add_symmetric(id(a), id(b), Channel::Callees, 1.0, evidence())
                .expect("edge");
        }
        m
    }

    fn clique(base: u32, size: u32) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for i in 0..size {
            for j in (i + 1)..size {
                out.push((base + i, base + j));
            }
        }
        out
    }

    fn chain(base: u32, size: u32) -> Vec<(u32, u32)> {
        (0..size.saturating_sub(1))
            .map(|i| (base + i, base + i + 1))
            .collect()
    }

    /// How many distinct communities a map holds.
    ///
    /// Not `communities.len()`: the map is keyed by node, so that is always the
    /// node count and says nothing about how the nodes were grouped.
    fn group_count(communities: &Communities) -> usize {
        communities.values().copied().collect::<HashSet<_>>().len()
    }

    /// Every node is placed, and no node is placed twice.
    fn assert_partitions(nodes: &[EntityId], communities: &Communities) {
        let placed: Vec<EntityId> = communities.keys().copied().collect();
        let mut expected = nodes.to_vec();
        expected.sort_unstable();
        expected.dedup();
        assert_eq!(
            placed, expected,
            "every node asked about must come back, exactly once"
        );
        let mut seen = HashSet::new();
        for (id, community) in communities {
            assert!(
                seen.insert(*id),
                "{} was assigned to {community} more than once",
                id
            );
        }
    }

    #[test]
    fn an_empty_graph_has_no_communities() {
        let m = InfluenceMatrix::new();
        assert!(louvain(&m, &[]).is_empty());
    }

    #[test]
    fn every_node_lands_in_exactly_one_community() {
        let mut pairs = clique(1, 6);
        pairs.extend(clique(20, 6));
        pairs.push((1, 21));
        let m = undirected(&pairs);
        let nodes = ids(1..27);
        let communities = louvain(&m, &nodes);
        assert_partitions(&nodes, &communities);
    }

    #[test]
    fn a_clique_is_one_community() {
        let m = undirected(&clique(1, 8));
        let communities = louvain(&m, &ids(1..9));
        assert_eq!(communities.len(), 8, "all eight members are placed");
        assert_eq!(group_count(&communities), 1, "a clique is indivisible");
    }

    #[test]
    fn a_disconnected_graph_gives_one_community_per_component() {
        // Three components, deliberately unequal so the size ordering is
        // exercised rather than accidentally satisfied by equal groups.
        let mut pairs = clique(1, 5);
        pairs.extend(clique(10, 3));
        pairs.extend(chain(20, 3));
        let m = undirected(&pairs);
        let mut nodes = ids(1..6);
        nodes.extend(ids(10..13));
        nodes.extend(ids(20..23));
        let communities = louvain(&m, &nodes);

        assert_eq!(communities[&id(1)], communities[&id(5)]);
        assert_eq!(communities[&id(10)], communities[&id(12)]);
        assert_eq!(communities[&id(20)], communities[&id(22)]);
        assert_ne!(communities[&id(1)], communities[&id(10)]);
        assert_ne!(communities[&id(10)], communities[&id(20)]);
        assert_ne!(communities[&id(20)], communities[&id(1)]);
        assert_eq!(
            group_count(&communities),
            3,
            "exactly one community per component"
        );
    }

    #[test]
    fn an_isolated_symbol_is_its_own_community() {
        // The failure the degree-penalty term exists to prevent: with the gain
        // reduced to "most edges into a neighbour community", an isolated node
        // ties with every candidate and joins whichever one sorts first. Here
        // that would put both isolated symbols inside the clique's community,
        // and a community of six that is really two things.
        let m = undirected(&clique(1, 4));
        let communities = louvain(&m, &ids(1..7));
        assert_eq!(group_count(&communities), 3, "clique, and two alone");
        assert_eq!(members(&communities)[&communities[&id(5)]], vec![id(5)]);
        assert_eq!(members(&communities)[&communities[&id(6)]], vec![id(6)]);
        // Neither of them is adjacent to anything, and neither is adjacent to the
        // other, so they are two singleton communities and not one of two.
        assert_ne!(communities[&id(5)], communities[&id(6)]);
        assert_ne!(communities[&id(5)], communities[&id(1)]);
    }

    #[test]
    fn two_dense_groups_joined_by_one_edge_stay_apart() {
        // The second property the degree penalty buys: the bridge is worth
        // something to both sides, but the size of the group being joined is
        // worth more, so the bridge loses.
        let mut pairs = clique(1, 6);
        pairs.extend(clique(10, 6));
        pairs.push((1, 10));
        let m = undirected(&pairs);
        let communities = louvain(&m, &ids(1..13));
        assert_eq!(communities[&id(1)], communities[&id(6)]);
        assert_eq!(communities[&id(10)], communities[&id(12)]);
        assert_ne!(communities[&id(1)], communities[&id(10)]);
    }

    #[test]
    fn the_result_is_identical_across_runs() {
        let mut pairs = clique(1, 5);
        pairs.extend(clique(10, 5));
        pairs.extend(chain(20, 4));
        pairs.push((5, 20));
        let m = undirected(&pairs);
        let nodes = ids(1..25);
        let first = louvain(&m, &nodes);
        for _ in 0..8 {
            assert_eq!(louvain(&m, &nodes), first, "runs must not drift");
        }
    }

    #[test]
    fn the_result_does_not_depend_on_the_order_nodes_are_supplied_in() {
        let mut pairs = clique(1, 5);
        pairs.extend(clique(10, 5));
        pairs.extend(chain(20, 4));
        pairs.push((5, 20));
        let m = undirected(&pairs);
        let ascending = ids(1..25);
        let expected = louvain(&m, &ascending);

        let reversed: Vec<EntityId> = ascending.iter().rev().copied().collect();
        assert_eq!(louvain(&m, &reversed), expected, "reversed input");

        // Interleave, which is neither ascending nor descending and is the shape
        // a caller collecting from a hash map would produce.
        let mut interleaved: Vec<EntityId> = Vec::with_capacity(ascending.len());
        let (low, high) = ascending.split_at(ascending.len() / 2);
        for (a, b) in low.iter().zip(high) {
            interleaved.push(*a);
            interleaved.push(*b);
        }
        interleaved.extend_from_slice(&ascending[ascending.len() / 2..]);
        assert_eq!(louvain(&m, &interleaved), expected, "interleaved input");

        // A caller that hands the same id twice must not get a different answer.
        let mut duplicated = ascending.clone();
        duplicated.extend(ascending.iter().take(5).copied());
        assert_eq!(louvain(&m, &duplicated), expected, "repeated ids");
    }

    #[test]
    fn the_result_does_not_depend_on_the_order_edges_were_recorded_in() {
        // The same guarantee one level down. `objects_on` returns a set, so the
        // matrix itself is order-free — but only if the graph builder does not
        // reintroduce order on the way out.
        let mut pairs = clique(1, 5);
        pairs.extend(clique(10, 5));
        pairs.extend(chain(20, 4));
        pairs.push((5, 20));
        let mut reversed = pairs.clone();
        reversed.reverse();
        let forward = undirected(&pairs);
        let backward = undirected(&reversed);
        let nodes = ids(1..25);
        assert_eq!(louvain(&forward, &nodes), louvain(&backward, &nodes));
    }

    #[test]
    fn a_pair_related_three_ways_is_one_neighbour_not_three() {
        // Weighting an edge by how many channels describe it would make the
        // communities a function of extractor coverage rather than of the code,
        // and adding a channel to the taxonomy would silently re-partition every
        // graph it was ever run against.
        let mut m = InfluenceMatrix::new();
        for channel in [Channel::Callees, Channel::TypeUsers, Channel::Tests] {
            m.add_symmetric(id(1), id(2), channel, 1.0, evidence())
                .expect("edge");
        }
        let single = undirected(&[(1, 2)]);
        let nodes = ids(1..3);
        assert_eq!(louvain(&m, &nodes), louvain(&single, &nodes));
        assert_eq!(cohesion_score(&m, &nodes), 1.0, "one edge, not three");
    }

    #[test]
    fn community_ids_are_numbered_largest_first() {
        // The canonical order, asserted as a property of the whole numbering
        // rather than against a hand-written expectation: ids ascending must
        // mean sizes non-increasing, with no ties broken by insertion.
        let mut pairs = clique(1, 7);
        pairs.extend(chain(20, 3));
        pairs.extend(clique(30, 4));
        let m = undirected(&pairs);
        let communities = louvain(&m, &ids(1..34));
        let sizes = members(&communities);
        let ordered: Vec<(CommunityId, usize)> = sizes
            .iter()
            .map(|(community, group)| (*community, group.len()))
            .collect();
        assert!(ordered.windows(2).all(|w| w[0].1 >= w[1].1), "{ordered:?}");
        assert_eq!(ordered[0].0, CommunityId(0), "c0 is the largest group");
        // Equal sizes must come out in lowest-member order, so a rerun cannot
        // swap two same-sized groups by accident.
        let tied: Vec<&Vec<EntityId>> = sizes
            .values()
            .filter(|group| group.len() == ordered.last().expect("a group").1)
            .collect();
        let mut previous = EntityId::from_raw(0);
        for group in tied {
            assert!(group[0] > previous, "tie order moved backwards: {group:?}");
            previous = group[0];
        }
    }

    #[test]
    fn a_relationship_is_found_on_whichever_channel_records_it() {
        // A one-directional edge, stored on a channel that propagates backwards,
        // read forward from the only endpoint that can see it.
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Dependencies, 1.0, evidence())
            .expect("edge");
        let communities = louvain(&m, &ids(1..3));
        assert_eq!(communities[&id(1)], communities[&id(2)]);

        // And the channel that is its own inverse still counts.
        let mut on_importers = InfluenceMatrix::new();
        on_importers
            .add_edge(id(3), id(4), Channel::Importers, 1.0, evidence())
            .expect("edge");
        let communities = louvain(&on_importers, &ids(3..5));
        assert_eq!(communities[&id(3)], communities[&id(4)]);
    }

    #[test]
    fn an_id_outside_the_key_space_is_simply_isolated() {
        // `to_bits` refuses to narrow an id past 31 bits, so no edge can ever
        // name one. It must still be placed, not dropped.
        let m = undirected(&clique(1, 3));
        let wide = EntityId::new(2, 5);
        let mut nodes = ids(1..4);
        nodes.push(wide);
        let communities = louvain(&m, &nodes);
        assert_eq!(
            communities.len(),
            4,
            "all three clique members and the wide id"
        );
        assert_eq!(
            members(&communities)[&communities[&wide]],
            vec![wide],
            "nothing is adjacent to an id the matrix cannot store"
        );
    }

    #[test]
    fn cohesion_of_a_clique_is_one() {
        let m = undirected(&clique(1, 4));
        let community = ids(1..5);
        assert!((cohesion_score(&m, &community) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cohesion_counts_a_symmetric_pair_once() {
        // The predecessor scored this 2.0: one relationship, stored both ways,
        // counted twice against a maximum of 1. A score can exceed its own bound
        // and it is not a score.
        let m = undirected(&[(1, 2)]);
        let score = cohesion_score(&m, &ids(1..3));
        assert!((score - 1.0).abs() < f64::EPSILON, "got {score}");
        assert!(score <= 1.0);
    }

    #[test]
    fn cohesion_of_an_edgeless_community_is_zero() {
        let m = InfluenceMatrix::new();
        assert_eq!(cohesion_score(&m, &ids(1..5)), 0.0);
    }

    #[test]
    fn cohesion_of_less_than_two_members_is_zero() {
        let m = undirected(&[(1, 2)]);
        assert_eq!(cohesion_score(&m, &[]), 0.0);
        assert_eq!(cohesion_score(&m, &[id(1)]), 0.0);
    }

    #[test]
    fn cohesion_ignores_edges_leaving_the_community() {
        let mut pairs = clique(1, 3);
        pairs.extend(clique(10, 3));
        pairs.push((1, 10));
        let m = undirected(&pairs);
        assert!((cohesion_score(&m, &ids(1..4)) - 1.0).abs() < f64::EPSILON);
        assert!((cohesion_score(&m, &ids(10..13)) - 1.0).abs() < f64::EPSILON);
        let both = [ids(1..4), ids(10..13)].concat();
        let score = cohesion_score(&m, &both);
        // Three pairs inside each half plus the one that bridges them, out of
        // fifteen possible.
        assert!((score - 7.0 / 15.0).abs() < 1e-9, "got {score}");
    }

    #[test]
    fn cohesion_ignores_a_repeated_member() {
        let m = undirected(&[(1, 2)]);
        let mut community = ids(1..3);
        community.extend(ids(1..3));
        let score = cohesion_score(&m, &community);
        assert!((score - 1.0).abs() < f64::EPSILON, "got {score}");
    }

    #[test]
    fn a_community_is_labelled_by_its_most_connected_member() {
        // A star of 4 leaves around a hub: the hub is what the group is about.
        let pairs: Vec<(u32, u32)> = (2..=5).map(|leaf| (1, leaf)).collect();
        let m = undirected(&pairs);
        let nodes = ids(1..6);
        let communities = louvain(&m, &nodes);
        assert_eq!(
            communities.values().copied().collect::<HashSet<_>>().len(),
            1
        );

        let labels = label_communities(&m, &communities);
        let community = *communities.values().next().expect("a community");
        assert_eq!(labels[&community], id(1), "the hub names the group");
    }

    #[test]
    fn labelling_breaks_a_degree_tie_on_the_lowest_id() {
        // Two disjoint pairs. Every member has degree one, so the whole graph is
        // a tie and only the tiebreak keeps the names stable.
        let m = undirected(&[(1, 2), (7, 8)]);
        let mut nodes = ids(1..3);
        nodes.extend(ids(7..9));
        let communities = louvain(&m, &nodes);
        assert_eq!(group_count(&communities), 2);
        let labels = label_communities(&m, &communities);
        assert_eq!(labels.len(), 2);
        let named: Vec<EntityId> = labels.values().copied().collect();
        assert!(
            named.contains(&id(1)) && named.contains(&id(7)),
            "{named:?}"
        );
        assert_eq!(label_communities(&m, &communities), labels, "stable");
    }

    #[test]
    fn a_small_graph_is_never_split() {
        // 25% of four nodes is one, so without the floor every community would
        // qualify as oversized.
        let m = undirected(&chain(1, 4));
        let nodes = ids(1..5);
        let mut communities = louvain(&m, &nodes);
        let before = communities.clone();
        let splits = split_oversized(&mut communities, &m, &nodes);
        assert!(splits.is_empty(), "{splits:?}");
        assert_eq!(communities, before);
    }

    #[test]
    fn an_indivisible_oversized_community_is_left_alone() {
        // A 20-node clique is over the threshold and has nothing to split into.
        // Reporting a split here would be a division invented to satisfy a rule.
        let m = undirected(&clique(1, 20));
        let nodes = ids(1..21);
        let mut communities = louvain(&m, &nodes);
        let before = communities.clone();
        assert!(split_oversized(&mut communities, &m, &nodes).is_empty());
        assert_eq!(communities, before, "an untouched grouping is untouched");
    }

    /// How many nodes the split fixture has.
    const SPLIT_TOTAL: u32 = 16;

    /// Two five-node cliques joined by a single call, with a node that reaches
    /// into both of them and is itself in a clique of six.
    ///
    /// The hub is what holds the two lobes in one community at the top level —
    /// and it is also what makes that community *open*, which is the only thing
    /// that can make it re-clusterable at all. A community whose members have no
    /// edges leaving it is reproduced exactly by the re-run, so `split_oversized`
    /// provably cannot split it, and a fixture without the hub would be testing
    /// nothing.
    fn split_fixture() -> InfluenceMatrix {
        let mut pairs = clique(1, 5);
        pairs.extend(clique(6, 10));
        pairs.push((5, 6));
        for k in 0..5 {
            pairs.push((1 + k, 11));
            pairs.push((6 + k, 11));
        }
        pairs.extend(clique(11, 16));
        undirected(&pairs)
    }

    #[test]
    fn an_oversized_community_is_split() {
        let m = split_fixture();
        let nodes = ids_inclusive(1..=SPLIT_TOTAL);
        let communities = louvain(&m, &nodes);
        let threshold = split_threshold(SPLIT_TOTAL as usize);
        let widest = members(&communities)
            .values()
            .map(|group| group.len())
            .max()
            .expect("a community");
        assert!(
            widest >= threshold,
            "the fixture must be oversized to test anything: {widest} < {threshold}"
        );

        let mut split = communities.clone();
        let splits = split_oversized(&mut split, &m, &nodes);
        assert_eq!(splits.len(), 1, "one community was oversized: {splits:?}");
        let (replaced, pieces) = &splits[0];
        assert!(pieces.len() >= 2, "{replaced} did not actually split");
        assert!(
            !pieces.contains(replaced),
            "a split must retire the community it replaced"
        );
        assert_partitions(&nodes, &split);
        assert_eq!(
            group_count(&split),
            group_count(&communities) + 1,
            "one group became two"
        );

        // The two lobes come apart, each intact — a split that shaves one member
        // off would be a different answer wearing the same name.
        let grouped = members(&split);
        let groups: Vec<&Vec<EntityId>> = grouped.values().collect();
        assert!(
            groups.contains(&&ids(6..11)),
            "the second lobe should stand alone: {groups:?}"
        );
        assert!(
            groups.contains(&&ids(12..17)),
            "the hub's own clique should stand alone: {groups:?}"
        );
        assert!(
            split_oversized(&mut split, &m, &nodes).is_empty(),
            "the pieces are no longer oversized"
        );
    }

    #[test]
    fn splitting_leaves_more_coherent_groups() {
        // The point of splitting: each piece describes a subsystem, so each piece
        // scores far better on cohesion than the blob it came out of.
        let m = split_fixture();
        let nodes = ids_inclusive(1..=SPLIT_TOTAL);
        let mut communities = louvain(&m, &nodes);
        let before: Vec<Vec<EntityId>> = members(&communities).into_values().collect();
        let widest_before = before.iter().map(|group| group.len()).max().unwrap();
        let cohesion_before = cohesion_score(&m, &before[0]);

        split_oversized(&mut communities, &m, &nodes);
        let after: Vec<Vec<EntityId>> = members(&communities).into_values().collect();
        assert!(
            after.len() > before.len(),
            "{} groups became {}",
            before.len(),
            after.len()
        );
        assert!(
            after.iter().all(|group| group.len() < widest_before),
            "every piece must be narrower than the whole: {after:?}"
        );
        for group in &after {
            assert!(
                cohesion_score(&m, group) > cohesion_before,
                "{group:?} is no more coherent than the blob"
            );
        }
    }

    #[test]
    fn splitting_is_order_independent() {
        let m = split_fixture();
        let ascending = ids_inclusive(1..=SPLIT_TOTAL);
        let mut forward = louvain(&m, &ascending);
        let mut backward = louvain(&m, &ascending.iter().rev().copied().collect::<Vec<_>>());
        assert!(!split_oversized(&mut forward, &m, &ascending).is_empty());
        split_oversized(&mut backward, &m, &ascending);
        assert_eq!(forward, backward);
    }

    #[test]
    fn splitting_an_unknown_community_leaves_the_map_alone() {
        let m = undirected(&clique(1, 20));
        let nodes = ids(1..21);
        let mut communities: Communities = Communities::new();
        communities.insert(id(1), CommunityId(7));
        let before = communities.clone();
        let splits = split_oversized(&mut communities, &m, &nodes);
        assert!(splits.is_empty(), "{splits:?}");
        assert_eq!(communities, before, "a node outside the map is not added");
    }
}
