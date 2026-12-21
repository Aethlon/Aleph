//! Graph analysis: how two things are connected, what the core is, what is central.
//!
//! ## What this module is for
//!
//! Every other question VANTA asks has a *declaration* behind it. A file declares
//! its symbols; a channel records one observed edge; [`crate::direct`] resolves a
//! name. Those answers can be checked, and a wrong one is caught by a test that
//! knows the truth.
//!
//! The three here cannot:
//!
//! - **How are these two symbols connected?** ([`shortest_path`]) Nothing declares
//!   a route between two symbols. The route is a property of the edges between
//!   them, and it changes when an unrelated edit adds one.
//! - **What is the load-bearing core of this repository?** ([`god_nodes`]) No
//!   extractor emits an "this is important" judgement. Importance has to be read
//!   off the graph, and the graph is the only thing that has an opinion.
//! - **What sits in the middle?** ([`centrality`]) Same: "everything between these
//!   two things goes through here" is a property of the graph and of nothing
//!   else.
//!
//! A derived answer that moves between two runs of the same content is *worse*
//! than no answer at all. An agent that remembered a path from one save would
//! find it gone in the next, and would have to re-derive it, and would not notice
//! that the two derivations disagreed. So determinism here is the feature and not
//! a refinement of it. There is no `rand` in this module, every iteration order
//! is imposed rather than inherited, and every tie is broken on the id.
//!
//! ## The bound, and why the return type carries it
//!
//! This is the load-bearing design decision in the file, so it is worth being
//! blunt about what it fixes.
//!
//! The hand-ported predecessor's `shortest_path` took a `max_visited` and, on
//! hitting it, returned `Ok(None)` — the *same* value it returned when there
//! genuinely was no path (`apps/desktop/src-tauri/src/memory/graph/scc.rs:345`). The signature
//! could not tell the two apart, the function had no other exit, and nothing was
//! logged. So on a large repository a caller asking a question the budget could
//! not afford received a confident, wrong, un-signalled "there is no path between
//! these two symbols": precisely the claim an agent will act on by re-implementing
//! whatever the missing link was.
//!
//! [`PathOutcome`] makes that unrepresentable. A search that finishes its
//! component reports [`PathOutcome::Exhausted`] with `truncated: false`; a search
//! that stopped at the bound reports `truncated: true` and says how many nodes it
//! looked at. There is deliberately **no** `impl From<PathOutcome> for
//! Option<Vec<EntityId>>`: that shim would reinstate the bug as a convenience,
//! and a convenience is exactly what got the predecessor here.
//!
//! The bound is an [`Option<usize>`] rather than a bare `usize` so that "no limit"
//! has to be written down. [`DEFAULT_MAX_VISITED`] is the number the predecessor
//! hard-coded invisibly, offered as a suggestion instead of applied as a policy —
//! a bound the caller did not choose is the same defect wearing a different hat.
//!
//! The same principle governs [`CentralityReport`]: Brandes' betweenness needs one
//! breadth-first search per node, so bounding the number of *roots* bounds the
//! work — and a partial sum of betweenness is an under-estimate, never an
//! over-estimate, which is the only direction a truncated centrality answer is
//! allowed to be wrong in. Under-reporting a hub is a weaker claim than
//! over-reporting one.
//!
//! ## Direction, and the flag this deliberately ignores
//!
//! [`Channel::propagates_reverse`] marks the channels whose useful direction is
//! the reverse of storage: a call is extracted caller ? callee, but a signature
//! change at the callee travels back to the caller.
//!
//! This module does **not** read it, and that is the decision a reviewer is most
//! likely to query — [`InfluenceMatrix::edges_from`] *does* read it. The difference
//! is what each function is for:
//!
//! - [`InfluenceMatrix::edges_from`] renders a context's relationship list, and
//!   there the propagation direction *is* the answer, so a linear
//!   [`InfluenceMatrix::subjects_on`] scan per node is worth paying.
//! - Here, direction is the question, so it becomes a parameter ([`Direction`]) and
//!   the traversal is always a forward [`InfluenceMatrix::objects_on`] set read. It
//!   does not have to be, but it can be: [`InfluenceMatrix::add_symmetric`] writes a
//!   relationship under a channel *and* under that channel's inverse, so
//!   `Callers` is keyed by the *callee* with its callers as objects. A forward read
//!   of `Callers` therefore already points the way a change travels, and honouring
//!   `propagates_reverse` on top of that would replace a hash lookup with a scan of
//!   a whole channel — the difference between a search that costs the frontier and
//!   one that costs the repository.
//!
//! Two consequences change answers, so they are stated rather than left to be
//! discovered:
//!
//! - Passing [`Channel::ALL`] makes [`Direction`] irrelevant, because every
//!   channel's inverse is already in the slice. That is the cheap form of the
//!   predecessor's undirected question, and the two spellings are asserted to
//!   agree in `passing_every_channel_makes_the_direction_moot`.
//! - A relationship recorded with bare [`InfluenceMatrix::add_edge`] stays visible
//!   from one end only, even under [`Direction::Undirected`], because the mirror
//!   does not exist to be read. Half a relationship is a better answer than a
//!   graph the store never recorded. See
//!   `a_one_way_edge_is_not_made_symmetric_by_asking_for_it`.
//!
//! ## Degree is counted in neighbours, not in edge rows
//!
//! The predecessor's digest counted one increment per *edge row* per endpoint
//! (`apps/desktop/src-tauri/src/memory/graph/digest.rs:32`). Two consequences, both wrong:
//!
//! - A relationship the store holds twice — once per direction, because of
//!   `add_symmetric` — contributed 2 to each endpoint's degree, so a single call
//!   looked like two.
//! - A relationship recorded on three channels contributed 6, so "highest degree"
//!   was substantially a measure of how many kinds of relationship the extractors
//!   happened to agree on, and adding a channel to the taxonomy would have
//!   re-ranked the core of the repository.
//!
//! [`GodNode::degree`] counts *distinct neighbours*, which is the union of the two
//! directional halves rather than their sum — the halves overlap by construction,
//! because the store writes both directions. A relationship is one neighbour
//! however many ways it was recorded, the same unweighted rule [`crate::cluster`]
//! applies to its adjacency and for the same reason. The two halves are also
//! reported separately ([`GodNode::out_degree`], [`GodNode::in_degree`]), because
//! "everything routes through this" and "this reaches everything" are different
//! claims and a caller assembling an impact surface needs to know which one it
//! has.
//!
//! ## What is not here
//!
//! No persistence. The store is authoritative and every index in this crate is
//! derived from it, so an "analysis table" would be a fourth copy of something
//! [`crate::store`] can rebuild.
//!
//! No labels and no markdown. The predecessor's digest rendered
//! `Key entities: {names}`, and the names came from a display string the index
//! does not hold — a symbol is an [`EntityId`] until [`crate::direct`] resolves it.
//! Producing text here would mean reading a different index with a different
//! failure story, and a name that silently disappeared when resolution failed
//! would be worse than an id. [`crate::cluster::label_communities`] draws the same
//! line for community names; prose belongs to the app layer.
//!
//! No community detection and no cohesion score. That is [`crate::cluster`], which
//! already holds [`Communities`], [`CommunityId`] and its `cohesion_score`. The one
//! thing borrowed from it is [`god_nodes_per_community`], which *composes* the two
//! rather than re-deriving a grouping that could disagree with it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use vanta_core::{Channel, EntityId};

use crate::cluster::{Communities, CommunityId};
use crate::influence::{InfluenceMatrix, FLOOR};

/// Recommended ceiling on the nodes one path search may touch.
///
/// The predecessor's `PATH_MAX_VISITED` was 20,000, and it was not a bound the
/// caller could see, choose, or detect having been hit — see the module docs. This
/// is the same number, offered as a recommendation rather than applied as policy.
pub const DEFAULT_MAX_VISITED: usize = 20_000;

/// Default maximum number of god nodes to list in architectural summaries.
pub const DEFAULT_GOD_NODE_LIMIT: usize = 10;

/// Which way a walk is allowed to go.
///
/// A parameter rather than a constant because the honest answer differs per
/// question, and the predecessor's mistake was to have exactly one answer baked in
/// (`apps/desktop/src-tauri/src/memory/graph/scc.rs:314`, a `UNION` of both directions in SQL,
/// applied to every question without asking which question was being asked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Only what a change at the subject reaches: one forward
    /// [`InfluenceMatrix::objects_on`] read per channel.
    ///
    /// The narrow, directional question — "if this symbol's signature moves, which
    /// symbols can observe it?" — and the one a dependency graph should be asked,
    /// because a graph and its transpose are different graphs.
    Propagation,
    /// The relationship from either end: the forward read, plus the forward read of
    /// each channel's inverse.
    ///
    /// Still two set reads and no scan. This is the predecessor's navigation
    /// question, and the right one when the caller is asking *is there a route*
    /// rather than *what does this reach*.
    Undirected,
}

/// The result of a path search, which can fail in two distinguishable ways.
///
/// There is no conversion into `Option`, and the omission is deliberate: see the
/// module docs. A caller that wants the ergonomic form has to write the `match`,
/// and the `match` is where the truncation stops being invisible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathOutcome {
    /// A route was found.
    Found {
        /// The nodes on the route, endpoints inclusive. Non-empty, and it starts
        /// at `from` and ends at `to`.
        nodes: Vec<EntityId>,
        /// `nodes.len() - 1`.
        ///
        /// Redundant, and kept anyway. The predecessor returned
        /// `Option<Vec<String>>`, so every caller that wanted a hop count wrote
        /// `len() - 1` by hand — and the one call that cannot do that arithmetic is
        /// the zero-length path, `from == to`, which returns a one-element vector.
        /// Eight bytes per search is not worth a subtraction with exactly one wrong
        /// answer.
        edges: usize,
    },
    /// No route was found. Whether that is a fact or a budget is `truncated`.
    Exhausted {
        /// Distinct nodes the search touched, including `from`. `0` when the search
        /// never started — an endpoint the matrix cannot name, or a bound of zero.
        visited: usize,
        /// `true` when the search stopped because it hit `max_visited` rather than
        /// because it ran out of nodes.
        ///
        /// This is the whole reason the type exists. `true` means "no route was
        /// found *within the budget*", which is not a statement about the graph and
        /// must never be presented to an agent as one.
        truncated: bool,
    },
}

impl PathOutcome {
    /// Whether a route was found.
    pub fn is_found(&self) -> bool {
        matches!(self, PathOutcome::Found { .. })
    }

    /// Whether the search stopped at its bound rather than finishing.
    pub fn is_truncated(&self) -> bool {
        matches!(
            self,
            PathOutcome::Exhausted {
                truncated: true,
                ..
            }
        )
    }

    /// The nodes on the route, or `None` when there is no route.
    ///
    /// Named rather than left to pattern matching because a caller that asks this
    /// has already decided it does not care about the distinction — which is fine,
    /// as long as it had to ask [`PathOutcome::is_truncated`] to find out.
    pub fn nodes(&self) -> Option<&[EntityId]> {
        match self {
            PathOutcome::Found { nodes, .. } => Some(nodes),
            PathOutcome::Exhausted { .. } => None,
        }
    }

    /// Distinct nodes the search touched.
    ///
    /// `0` for a [`PathOutcome::Found`]: a route is a fact about the graph, not a
    /// measurement of the search, and reporting the search size beside it invites a
    /// caller to compare two searches' costs as though their answers were
    /// commensurable.
    pub fn visited(&self) -> usize {
        match self {
            PathOutcome::Found { .. } => 0,
            PathOutcome::Exhausted { visited, .. } => *visited,
        }
    }

    /// Build a [`PathOutcome::Found`] from a node list, deriving the hop count.
    ///
    /// The one place the two fields are established, so `edges` cannot drift from
    /// the list it claims to describe. `saturating_sub` rather than `- 1` because
    /// an empty list is representable in the type system even though no caller
    /// produces one, and a panic in a constructor is a poor way to find that out.
    fn found(nodes: Vec<EntityId>) -> Self {
        let edges = nodes.len().saturating_sub(1);
        PathOutcome::Found { nodes, edges }
    }
}

/// The shortest route between two symbols.
///
/// A breadth-first walk, so the first time `to` is reached it is by a shortest
/// route — the property the whole method rests on, and it holds regardless of
/// `max_visited`, because a bound prunes the search without reordering it. See
/// `a_target_found_at_the_bound_is_still_a_path`.
///
/// `direction` decides which way the walk may go; `channels` decides which
/// relationships count at all; `floor` drops the ones that are speculation;
/// `max_visited` bounds the work and is *reported* rather than applied silently.
pub fn shortest_path(
    matrix: &InfluenceMatrix,
    from: EntityId,
    to: EntityId,
    channels: &[Channel],
    floor: f64,
    direction: Direction,
    max_visited: Option<usize>,
) -> PathOutcome {
    // Ahead of everything else, including the key-space check: a zero-length path
    // is a fact about the two arguments and costs no search, so it is answered
    // whatever the budget says. A bound of zero forbids *looking at* the source,
    // and refusing to say "a symbol is itself" on those grounds would be a
    // strange place for the budget to have opinions.
    if from == to {
        return PathOutcome::found(vec![from]);
    }
    // An id that does not narrow to the matrix's key space cannot be named by any
    // edge in it, so no route can exist. That is a fact about the graph and is
    // reported as exhaustion rather than truncation — the distinction the whole
    // type is about, applied at the one place it is cheap to get right.
    let (Some(from_bits), Some(to_bits)) = (from.to_bits(), to.to_bits()) else {
        return PathOutcome::Exhausted {
            visited: 0,
            truncated: false,
        };
    };

    bfs(from_bits, to_bits, max_visited, |slot| {
        let subject = EntityId::from_raw(slot as u64);
        match direction {
            Direction::Propagation => reachable_from(matrix, subject, channels, floor),
            Direction::Undirected => {
                let mut neighbours = reachable_from(matrix, subject, channels, floor);
                neighbours.extend(reaching(matrix, subject, channels, floor));
                neighbours.sort_unstable();
                neighbours.dedup();
                neighbours
            }
        }
    })
}

/// [`shortest_path`] over every channel, which makes [`Direction`] moot.
///
/// The convenience form of the reference question — "is there a route between
/// these two symbols", with no interest in which way the relationships run —
/// because [`Channel::ALL`] contains each channel's inverse and so already reads
/// every relationship both ways.
pub fn shortest_path_anywhere(
    matrix: &InfluenceMatrix,
    from: EntityId,
    to: EntityId,
    max_visited: Option<usize>,
) -> PathOutcome {
    shortest_path(
        matrix,
        from,
        to,
        &Channel::ALL,
        FLOOR,
        Direction::Propagation,
        max_visited,
    )
}

/// The bounded breadth-first search, over a neighbour function.
///
/// Split out of [`shortest_path`] for two reasons. The bound and the `truncated`
/// report live here, so there is exactly one copy of them and no caller can opt
/// out of the reporting. And it is testable against a synthetic neighbour
/// function — which is how a self-loop gets exercised, because
/// [`InfluenceMatrix::add_edge`] refuses to store one, so no matrix can supply the
/// fixture that the property needs.
///
/// Iterative, and not incidentally: the depth of this walk is the length of the
/// longest shortest path in the graph, which on a monorepo's import spine is
/// thousands. A recursive walk would spend a machine frame per hop.
fn bfs<F>(from: u32, to: u32, max_visited: Option<usize>, mut neighbours_of: F) -> PathOutcome
where
    F: FnMut(u32) -> Vec<u32>,
{
    if from == to {
        return PathOutcome::found(vec![EntityId::from_raw(from as u64)]);
    }
    if max_visited == Some(0) {
        return PathOutcome::Exhausted {
            visited: 0,
            truncated: true,
        };
    }

    // A `HashSet` is acceptable here *only* because nothing iterates it: the walk
    // asks `insert` for a yes/no and `len` for the budget, and neither depends on
    // the hash seed. The dense `Vec` that would obviously be better cannot be used,
    // because a slot index needs a dense id space and `EntityId` is not one — ids
    // are handed out in extraction order with a hole left by every retired entity
    // (`vanta_core::EntityAllocator`).
    let mut visited: HashSet<u32> = HashSet::new();
    let mut parent: HashMap<u32, u32> = HashMap::new();
    let mut queue: VecDeque<u32> = VecDeque::new();
    visited.insert(from);
    queue.push_back(from);

    while let Some(current) = queue.pop_front() {
        for candidate in neighbours_of(current) {
            if visited.contains(&candidate) {
                continue;
            }
            // The budget is tested *before* the insert, so `visited` never exceeds
            // `max_visited` — a search that reported a count its caller had already
            // capped would be asking the caller to trust it for nothing. Testing it
            // here also cannot lie: reaching the wall requires an unvisited
            // candidate to exist, and a candidate of `current` is in `from`'s
            // component, so the component is provably not yet exhausted.
            let has_room = max_visited.is_none_or(|bound| visited.len() < bound);
            if !has_room {
                return PathOutcome::Exhausted {
                    visited: visited.len(),
                    truncated: true,
                };
            }
            visited.insert(candidate);
            parent.insert(candidate, current);
            // Reached *before* the budget is spent on the next candidate,
            // deliberately. This is the last node the budget can afford, and
            // returning `Exhausted` here would be the precise lie this type exists
            // to prevent: a route that ends on the last permitted node is still a
            // route, and still the shortest one, because discovery order in a
            // breadth-first walk does not depend on the bound.
            if candidate == to {
                return PathOutcome::found(reconstruct(&parent, from, to));
            }
            queue.push_back(candidate);
        }
    }

    // The queue drained. Whatever was not reached is genuinely unreachable: the
    // walk has seen every node in `from`'s component, and `to` was not in it.
    PathOutcome::Exhausted {
        visited: visited.len(),
        truncated: false,
    }
}

/// Walk `parent` back from `to` to `from`, inclusive.
///
/// `from` is pushed when the chain runs out, which happens exactly at it, because
/// it is the one node never given a parent. The list is then reversed, so it reads
/// from `from` to `to` — the direction the caller asked in, and therefore the
/// direction a caller will render.
fn reconstruct(parent: &HashMap<u32, u32>, from: u32, to: u32) -> Vec<EntityId> {
    let mut nodes = vec![EntityId::from_raw(to as u64)];
    let mut cursor = to;
    while let Some(&previous) = parent.get(&cursor) {
        nodes.push(EntityId::from_raw(previous as u64));
        cursor = previous;
    }
    debug_assert_eq!(
        cursor, from,
        "a discovered node must chain back to the source"
    );
    nodes.reverse();
    nodes
}

/// Objects on `channels`, read forward: what a change at `subject` reaches.
///
/// A forward set read, ascending and de-duplicated. Ascending because every walk
/// in this module iterates a neighbour list and a deterministic walk is the whole
/// contract; de-duplicated because a relationship recorded on three channels is
/// one neighbour, and counting it three times would make a walk's branching factor
/// a function of extractor coverage rather than of the code.
///
/// A self-edge is dropped rather than followed. [`InfluenceMatrix::add_edge`]
/// already refuses to store one — containment makes every symbol depend on itself
/// — so this cannot fire on a matrix built through the API. It is here because the
/// neighbour set must not depend on the matrix's refusal, and a store scan or a
/// caller's own edge list can still hand one over. `visited` would absorb a
/// self-edge without looping; excluding it keeps the degree arithmetic honest too.
fn objects(
    matrix: &InfluenceMatrix,
    subject: EntityId,
    channels: impl Iterator<Item = Channel>,
    floor: f64,
) -> Vec<u32> {
    let Some(subject_bits) = subject.to_bits() else {
        return Vec::new();
    };
    let mut out: Vec<u32> = Vec::new();
    for channel in channels {
        for raw in matrix.objects_on(channel, subject) {
            if raw == subject_bits {
                continue;
            }
            let object = EntityId::from_raw(raw as u64);
            // A speculative relationship is worth surfacing as a caveat — see
            // `partition_by_confidence` — but it is not evidence that a route
            // exists, which is the claim being made here. Same rule, and the same
            // "no detail means fact" default, as `InfluenceMatrix::frontier`.
            let above = matrix
                .detail(subject, object, channel)
                .is_none_or(|d| d.confidence >= floor);
            if above {
                out.push(raw);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// What a change at `subject` reaches on `channels`: the forward read.
fn reachable_from(
    matrix: &InfluenceMatrix,
    subject: EntityId,
    channels: &[Channel],
    floor: f64,
) -> Vec<u32> {
    objects(matrix, subject, channels.iter().copied(), floor)
}

/// What reaches `subject` on `channels`: the forward read of each channel's
/// inverse.
///
/// Still forward, and that is the point of routing it through `inverse()` rather
/// than through [`Channel::propagates_reverse`]; see the module docs. A
/// self-inverse channel — `TypeUsers`, `Importers`, `Tests` — reads the same set
/// as [`reachable_from`], because `add_symmetric` writes it both ways under the
/// same name and the store cannot distinguish the halves. That is a property of
/// those channels rather than a fallback, and it means a set-like relationship
/// shows up in both directions however the graph is cut.
fn reaching(
    matrix: &InfluenceMatrix,
    subject: EntityId,
    channels: &[Channel],
    floor: f64,
) -> Vec<u32> {
    objects(matrix, subject, channels.iter().map(|c| c.inverse()), floor)
}

/// One node's standing in the graph, as a load-bearing entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GodNode {
    /// The symbol.
    pub id: EntityId,
    /// Distinct neighbours on either side, and the ranking key.
    ///
    /// The *union* of the two halves, not their sum, and that distinction is the
    /// whole reason this type exists next to the predecessor's: the store writes
    /// every symmetric relationship twice, so a sum would count one call as two.
    pub degree: usize,
    /// Distinct neighbours a change to `id` reaches.
    ///
    /// Overlaps [`GodNode::in_degree`] whenever a relationship is stored both ways,
    /// which is the normal case and not a defect in the count.
    ///
    /// Meaningful only when `channels` holds **at most one half of each inverse
    /// pair**. Under [`Channel::ALL`] it holds both, so `out_degree == in_degree`
    /// for a symmetric relationship and neither says which way anything flows — the
    /// same trap `scc::inverse_pairs` names, surfacing here as two equal numbers
    /// rather than as a wrong one. Pass one half per pair to read direction.
    pub out_degree: usize,
    /// Distinct neighbours that reach `id`. See [`GodNode::out_degree`] for when the
    /// two halves stay distinguishable.
    pub in_degree: usize,
}

/// The most-connected nodes in `nodes`, ranked.
///
/// The predecessor's answer to "what is this repository about", and the reason a
/// context package can be built without re-exploring: the first ten of these are
/// what to read first.
///
/// ## The tiebreak, stated because it is part of the answer
///
/// Ranked by `degree` descending, then by [`EntityId`] **ascending**. The tiebreak
/// is not cosmetic — equal degrees are the common case, not the corner case. Two
/// file pairs, four unrelated symbols, three modules importing the same two
/// utilities: a repository is full of them. Left alone, a stable sort over a
/// borrowed slice keeps whatever order the caller supplied, and for a node list
/// collected from a hash map that is a function of the hash seed — stable within a
/// process, different between two, and nothing in the return value would say so.
///
/// Ascending id rather than descending, because otherwise the whole list would go
/// out of order. Neither id direction is "more correct"; the rule only has to be
/// one that does not mention the input.
///
/// A node with no relationships is not a god node. It is excluded rather than
/// ranked last, so the budget of `limit` is spent on real candidates: on a sparse
/// graph the reference's list filled with id-ordered isolates, which is a ranking
/// that carries no information.
///
/// Returned best-first, capped at `limit` *after* the whole sort, so `limit` never
/// changes which nodes were considered — see `the_limit_caps_the_list_without_
/// reordering_it`.
pub fn god_nodes(
    matrix: &InfluenceMatrix,
    nodes: &[EntityId],
    channels: &[Channel],
    floor: f64,
    limit: usize,
) -> Vec<GodNode> {
    let graph = Neighbourhood::build(matrix, nodes, channels, floor);
    let mut ranked = rank_by_degree(&graph);
    ranked.truncate(limit);
    ranked
}

/// The ranking [`god_nodes`] returns, uncapped.
///
/// Separate so [`god_nodes_per_community`] can rank once over the whole graph and
/// then partition, rather than rebuilding the neighbourhood per community.
fn rank_by_degree(graph: &Neighbourhood) -> Vec<GodNode> {
    let mut ranked: Vec<GodNode> = (0..graph.nodes.len())
        .map(|i| GodNode {
            id: graph.nodes[i],
            degree: graph.undirected_degree(i as u32),
            out_degree: graph.out[i].len(),
            in_degree: graph.incoming[i].len(),
        })
        .filter(|node| node.degree > 0)
        .collect();
    ranked.sort_unstable_by(|a, b| b.degree.cmp(&a.degree).then_with(|| a.id.cmp(&b.id)));
    ranked
}

/// The most-connected node of each community in `communities`.
///
/// The composition the predecessor's digest actually shipped — a list of
/// subsystems, each with its key entities — expressed over [`crate::cluster`]'s
/// grouping rather than over a second, independently computed one.
///
/// This module derives no grouping of its own, which is the point: a community
/// discovered here and one discovered by [`crate::cluster::louvain`] would be
/// different partitions of the same graph, and a caller holding both would have no
/// way to tell which question it had asked. Communities with no relationships
/// yield no entry rather than an empty one, matching [`god_nodes`]'s treatment of
/// an isolated symbol.
///
/// Ascending by [`CommunityId`], and each list ranked exactly as [`god_nodes`]
/// ranks — lowest-id tiebreak included — so a community's key entities can be
/// compared against the graph-wide list and mean the same thing.
pub fn god_nodes_per_community(
    matrix: &InfluenceMatrix,
    communities: &Communities,
    channels: &[Channel],
    floor: f64,
    limit: usize,
) -> BTreeMap<CommunityId, Vec<GodNode>> {
    let members: Vec<EntityId> = communities.keys().copied().collect();
    let graph = Neighbourhood::build(matrix, &members, channels, floor);

    let mut grouped: BTreeMap<CommunityId, Vec<GodNode>> = BTreeMap::new();
    for node in rank_by_degree(&graph) {
        // Every ranked node came from the neighbourhood, which was built over
        // `members`, so the lookup cannot miss. Matched rather than unwrapped so a
        // future change to the scope rule fails here instead of panicking.
        let Some(&community) = communities.get(&node.id) else {
            continue;
        };
        let entry = grouped.entry(community).or_default();
        if entry.len() < limit {
            entry.push(node);
        }
    }
    // A community that had candidates but no room for one is absent rather than
    // present-and-empty: an empty list reads as "nothing was found here", which is
    // a different claim from "there is nothing here".
    grouped.retain(|_, group| !group.is_empty());
    grouped
}

/// One node's centrality, relative to the rest of `nodes`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Centrality {
    /// The symbol.
    pub id: EntityId,
    /// Fraction of the unordered pairs of *other* nodes whose shortest path runs
    /// through `id`, in `[0, 1]`.
    ///
    /// Zero for a graph with fewer than three nodes, which is not a rounding
    /// artefact: with two nodes there is no pair that could avoid either of them.
    pub betweenness: f64,
    /// Fraction of the other nodes reachable within the search's depth bound, in
    /// `[0, 1]`.
    ///
    /// An approximate closeness, and deliberately so — see [`centrality`].
    pub reach: f64,
}

/// The centrality scores, and how much of the graph produced them.
#[derive(Debug, Clone, PartialEq)]
pub struct CentralityReport {
    scores: Vec<Centrality>,
    roots_scanned: usize,
    roots_skipped: usize,
}

impl CentralityReport {
    /// The scores, best first.
    ///
    /// Ranked by `betweenness` descending, then `reach` descending, then by
    /// ascending id. Both scores descending because both are a claim about how much
    /// of the graph depends on this node; id ascending last, for the reason every
    /// other ranking in this crate breaks ties on an id. `total_cmp` rather than
    /// `<`, so the comparator stays a total order even if a later edit lets a `NaN`
    /// into a score — with `partial_cmp` such a value would compare false against
    /// everything and sort wherever it happened to land.
    pub fn scores(&self) -> &[Centrality] {
        &self.scores
    }

    /// How many nodes were used as breadth-first roots.
    pub fn roots_scanned(&self) -> usize {
        self.roots_scanned
    }

    /// How many were skipped by the root bound.
    pub fn roots_skipped(&self) -> usize {
        self.roots_skipped
    }

    /// Whether any node was skipped.
    ///
    /// When `true`, every `betweenness` here is a *partial* sum over the roots
    /// scanned, and therefore an under-estimate — never an over-estimate.
    pub fn is_truncated(&self) -> bool {
        self.roots_skipped > 0
    }
}

/// Score every node in `nodes` for betweenness and reach.
///
/// `depth` bounds [`Centrality::reach`] in hops; `max_roots` bounds the number of
/// breadth-first searches the betweenness pass may run, which is the only part of
/// this function whose cost is not linear in the graph. Both bounds are reported;
/// see [`CentralityReport::is_truncated`].
///
/// ## Betweenness, and not something else
///
/// Brandes' algorithm over the *undirected* projection — the same
/// [`Direction::Undirected`] view [`crate::cluster`] builds, and for the same
/// reason: a relationship recorded both ways is one relationship, and a central
/// node must not look central because it appears in three channels.
///
/// Katz and eigenvector centrality were both rejected. Each is a fixed-point
/// iteration whose convergence needs `α·λmax < 1`, and `λmax` is not known without
/// a power iteration whose convergence is the thing being asked about; running one
/// and checking the residual afterwards is precisely the non-deterministic,
/// unreported-budget shape this module exists to get rid of. Betweenness has no
/// convergence question at all — it is a finite sum of finite searches.
///
/// Closeness is replaced by [`Centrality::reach`] because closeness is an all-pairs
/// quantity with no useful bounded form: a depth-truncated version of it is no
/// longer closeness, and an exact one is `O(V·E)` for a score that on a small world
/// ranks nodes almost identically to degree. Reach is a claim this module can
/// actually make — "how much of the graph is one hop away" — and it degrades to
/// something false rather than to something meaningless when the depth runs out.
pub fn centrality(
    matrix: &InfluenceMatrix,
    nodes: &[EntityId],
    channels: &[Channel],
    floor: f64,
    depth: u32,
    max_roots: Option<usize>,
) -> CentralityReport {
    let graph = Neighbourhood::build(matrix, nodes, channels, floor);
    let count = graph.nodes.len();
    let roots = max_roots.map_or(count, |bound| bound.min(count));

    let mut betweenness = brandes(&graph, roots);
    // Undirected, so every pair is counted once from each endpoint's root and the
    // raw sum is twice the quantity. Then normalised, so the top score of any
    // graph is 1.0 and two graphs can be compared. Below three nodes the
    // denominator is zero and no pair can avoid any node, so the honest answer is
    // all zeroes rather than a division that produces `NaN`.
    for score in &mut betweenness {
        *score /= 2.0;
    }
    if count >= 3 {
        let max_pairs = ((count - 1) * (count - 2) / 2) as f64;
        for score in &mut betweenness {
            *score /= max_pairs;
        }
    } else {
        betweenness.fill(0.0);
    }

    let reach = reach_scores(&graph, depth);
    let mut scores: Vec<Centrality> = (0..count)
        .map(|slot| Centrality {
            id: graph.nodes[slot],
            betweenness: betweenness[slot],
            reach: reach[slot],
        })
        .collect();
    scores.sort_unstable_by(|a, b| {
        b.betweenness
            .total_cmp(&a.betweenness)
            .then_with(|| b.reach.total_cmp(&a.reach))
            .then_with(|| a.id.cmp(&b.id))
    });

    CentralityReport {
        scores,
        roots_scanned: roots,
        roots_skipped: count - roots,
    }
}

/// Brandes' betweenness over the first `roots` slots, unnormalised.
///
/// Every order here is imposed rather than inherited: roots ascend, and a root's
/// neighbour lists ascend, so the order floats are added in is a function of the
/// graph's content and not of a hash seed. Float addition is not associative, so an
/// unspecified summation order is a non-determinism that a test comparing two runs
/// would only catch when the two runs happened to disagree on the seed.
///
/// Visiting-stamped rather than cleared per root: a full `Vec` reset per root is
/// `O(V)` per search, and a graph with many isolated nodes would then spend its
/// whole budget clearing arrays of zeroes.
fn brandes(graph: &Neighbourhood, roots: usize) -> Vec<f64> {
    let count = graph.nodes.len();
    let mut score = vec![0.0f64; count];
    let mut sigma = vec![0.0f64; count];
    let mut delta = vec![0.0f64; count];
    let mut distance = vec![0u32; count];
    // `u32::MAX` rather than a second "seen" flag: the stamp *is* the seen flag, so
    // the inner loop is two loads instead of three.
    let mut stamp = vec![u32::MAX; count];

    for root in 0..roots {
        let token = root as u32;
        stamp[root] = token;
        distance[root] = 0;
        sigma[root] = 1.0;
        delta[root] = 0.0;
        // One vector for both phases, read forward then backward. Discovery order
        // is *breadth-first* — a cursor, not a `pop` — because the distances below
        // are fixed at first discovery, and a last-in-first-out walk discovers the
        // deep end of a branch before the shallow end of another, so a node reached
        // by both a long way and a short way gets stamped with the long one and its
        // short path never contributes to `sigma`. Reverse it for the accumulation
        // and every dependency is resolved before the node that depends on it.
        let mut walk = vec![root as u32];

        for head in 0.. {
            let Some(&v) = walk.get(head) else {
                break;
            };
            let (d_v, s_v) = (distance[v as usize], sigma[v as usize]);
            for w in graph.neighbours(v) {
                let w_slot = w as usize;
                if stamp[w_slot] != token {
                    stamp[w_slot] = token;
                    distance[w_slot] = d_v + 1;
                    sigma[w_slot] = s_v;
                    // Zeroed on touch rather than on clear: every read of `delta`
                    // below is guarded by `stamp == token`, so a node is only ever
                    // read after it has been written to zero.
                    delta[w_slot] = 0.0;
                    walk.push(w);
                } else if distance[w_slot] == d_v + 1 {
                    sigma[w_slot] += s_v;
                }
            }
        }

        while let Some(w) = walk.pop() {
            let (d_w, s_w) = (distance[w as usize], sigma[w as usize]);
            for pred in graph.neighbours(w) {
                let pred_slot = pred as usize;
                if stamp[pred_slot] == token && distance[pred_slot] + 1 == d_w {
                    let share = sigma[pred_slot] / s_w;
                    delta[pred_slot] += share * (1.0 + delta[w as usize]);
                }
            }
            // The root is not between itself and anything: it is an endpoint of
            // every path its own search found, and an endpoint is not "between".
            if w as usize != root {
                score[w as usize] += delta[w as usize];
            }
        }
    }

    score
}

/// The fraction of the graph each node can reach within `depth` hops.
///
/// The denominator is `count - 1`, so the node itself is excluded — it is
/// certainly reachable from itself, and counting it would put a floor of
/// `1/count` under every score. `depth == 0` therefore scores everything zero,
/// which is the right answer to a question about zero hops rather than a
/// degenerate one.
fn reach_scores(graph: &Neighbourhood, depth: u32) -> Vec<f64> {
    let count = graph.nodes.len();
    if count < 2 {
        return vec![0.0; count];
    }
    let span = (count - 1) as f64;
    let mut out = vec![0.0f64; count];
    let mut stamp = vec![u32::MAX; count];
    let mut layer = vec![0u32; count];

    for start in 0..count {
        let token = start as u32;
        stamp[start] = token;
        layer[start] = 0;
        let mut frontier = vec![start as u32];
        let mut reached = 0usize;
        for depth_here in 1..=depth {
            let mut next = Vec::new();
            for &slot in &frontier {
                for w in graph.neighbours(slot) {
                    let w_slot = w as usize;
                    if stamp[w_slot] != token {
                        stamp[w_slot] = token;
                        layer[w_slot] = depth_here;
                        next.push(w);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            reached += next.len();
            frontier = next;
        }
        out[start] = reached as f64 / span;
    }
    out
}

/// The bidirectional neighbourhood of an in-scope node set, read forward off the
/// matrix.
///
/// Dense slots rather than ids, because every pass in this module walks a
/// neighbour list once per node and the id space is sparse by construction —
/// [`vanta_core::EntityAllocator`] leaves a hole for every retired entity.
///
/// An edge is kept only when *both* endpoints are in `nodes`, for the reason
/// `SccGraph::new` keeps its scope: a score computed over a set the caller chose
/// must not change because an edge happened to leave it. Every node passed in is
/// still scored — an isolated symbol has a degree of zero and a centrality of
/// zero, which are answers, and dropping it would leave the output no longer
/// covering the question that was asked.
struct Neighbourhood {
    /// Dense slot to entity id, strictly ascending.
    nodes: Vec<EntityId>,
    /// Slot to what a change there reaches, ascending.
    out: Vec<Vec<u32>>,
    /// Slot to what reaches it, ascending.
    incoming: Vec<Vec<u32>>,
}

impl Neighbourhood {
    /// The projection of `matrix` restricted to `nodes`, over `channels`.
    ///
    /// Forward reads for both halves: `out` off the channels themselves and
    /// `incoming` off their inverses. Both are set reads; the subject-side
    /// [`InfluenceMatrix::subjects_on`] scan is never used, and the reason is in the
    /// module docs — using it would make this projection cost the index rather than
    /// the edges it was asked about.
    fn build(
        matrix: &InfluenceMatrix,
        nodes: &[EntityId],
        channels: &[Channel],
        floor: f64,
    ) -> Self {
        let mut ordered = nodes.to_vec();
        // Sorting and de-duplicating here is the entire insertion-order guarantee:
        // every vector below, and therefore every score, is a function of this one
        // ascending sequence.
        ordered.sort_unstable();
        ordered.dedup();
        let index: HashMap<u64, u32> = ordered
            .iter()
            .enumerate()
            .map(|(slot, id)| (id.raw(), slot as u32))
            .collect();

        let mut out = Vec::with_capacity(ordered.len());
        let mut incoming = Vec::with_capacity(ordered.len());
        // Ids to slots, dropping anything out of scope. `filter_map` rather than a
        // second filter pass because the ordering survives for free: `ordered` is
        // ascending by id, so the mapping is strictly increasing and the ascending
        // neighbour lists come out ascending *as slots* without a re-sort.
        let project = |raw: Vec<u32>| -> Vec<u32> {
            raw.into_iter()
                .filter_map(|raw| index.get(&(raw as u64)).copied())
                .collect()
        };
        for &subject in &ordered {
            out.push(project(reachable_from(matrix, subject, channels, floor)));
            incoming.push(project(reaching(matrix, subject, channels, floor)));
        }

        Neighbourhood {
            nodes: ordered,
            out,
            incoming,
        }
    }

    /// Every neighbour of a slot, ascending and de-duplicated.
    ///
    /// The union of the two halves, which is the [`Direction::Undirected`] view.
    /// Merged on the fly rather than materialised as a third list: the projection
    /// costs two neighbour vectors per node instead of three, and the union is the
    /// only thing every walk here wants — [`rank_by_degree`] is the sole consumer
    /// that needs the halves apart.
    fn neighbours(&self, slot: u32) -> impl Iterator<Item = u32> + '_ {
        let forwards = &self.out[slot as usize];
        let backwards = &self.incoming[slot as usize];
        let (mut i, mut j) = (0usize, 0usize);
        std::iter::from_fn(move || {
            // One comparison per step rather than a comparison-sort of the
            // concatenation, because both halves are already ascending and this
            // runs `O(V·E)` times. Every arm advances or finishes, so there is
            // no iteration to repeat.
            match (forwards.get(i), backwards.get(j)) {
                (Some(&a), Some(&b)) if a == b => {
                    i += 1;
                    j += 1;
                    Some(a)
                }
                (Some(&a), Some(&b)) if a < b => {
                    i += 1;
                    Some(a)
                }
                (Some(_), Some(&b)) => {
                    j += 1;
                    Some(b)
                }
                (Some(&a), None) => {
                    i += 1;
                    Some(a)
                }
                (None, Some(&b)) => {
                    j += 1;
                    Some(b)
                }
                (None, None) => None,
            }
        })
    }

    /// Distinct neighbours on either side.
    ///
    /// A walk of [`Neighbourhood::neighbours`], not `out.len() + incoming.len()`.
    /// The two halves overlap by construction — `add_symmetric` puts the same pair
    /// on both — so a sum would report every call as two, which is the
    /// predecessor's defect reproduced in a new file.
    fn undirected_degree(&self, slot: u32) -> usize {
        self.neighbours(slot).count()
    }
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

    fn speculative() -> Evidence {
        Evidence::DynamicDispatch { candidate_count: 3 }
    }

    /// Relationships recorded the way an extractor records them: both ways.
    ///
    /// The default fixture, because that is what the store produces, and the whole
    /// direction argument in the module docs only holds when the mirror exists.
    fn both_ways(pairs: &[(u32, u32)]) -> InfluenceMatrix {
        let mut m = InfluenceMatrix::new();
        for &(a, b) in pairs {
            m.add_symmetric(id(a), id(b), Channel::Callees, 1.0, evidence())
                .expect("edge");
        }
        m
    }

    /// A relationship recorded once, in the direction it was extracted.
    fn one_way(pairs: &[(u32, u32)]) -> InfluenceMatrix {
        let mut m = InfluenceMatrix::new();
        for &(a, b) in pairs {
            m.add_edge(id(a), id(b), Channel::Callees, 1.0, evidence())
                .expect("edge");
        }
        m
    }

    /// A path graph, related both ways.
    fn chain(base: u32, length: u32) -> Vec<(u32, u32)> {
        (0..length.saturating_sub(1))
            .map(|i| (base + i, base + i + 1))
            .collect()
    }

    fn star(hub: u32, leaves: u32) -> Vec<(u32, u32)> {
        (1..=leaves).map(|leaf| (hub, hub + leaf)).collect()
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

    /// The path walk every path test uses, unless it is testing the parameters.
    fn walk(m: &InfluenceMatrix, from: u32, to: u32, max_visited: Option<usize>) -> PathOutcome {
        shortest_path(
            m,
            id(from),
            id(to),
            &[Channel::Callees],
            FLOOR,
            Direction::Propagation,
            max_visited,
        )
    }

    /// Whether two symbols are related in *any* recorded direction, on any channel.
    ///
    /// A graph-level truth, so the property check below does not depend on the same
    /// channel list the walk happened to use.
    fn related(m: &InfluenceMatrix, a: EntityId, b: EntityId) -> bool {
        Channel::ALL.iter().any(|&channel| {
            m.objects_on(channel, a)
                .contains(b.to_bits().expect("in the key space"))
        })
    }

    /// Assert the two properties every reported path must have: it runs from one
    /// endpoint to the other, and every consecutive pair is related.
    ///
    /// "There is a path" is only useful if it is a path. The predecessor's type
    /// could not distinguish a route from an empty vector, so this is asserted
    /// rather than assumed.
    fn assert_is_a_path(m: &InfluenceMatrix, outcome: &PathOutcome, from: u32, to: u32) {
        let PathOutcome::Found { nodes, edges } = outcome else {
            panic!("expected a path, got {outcome:?}");
        };
        assert_eq!(nodes.first(), Some(&id(from)), "a path starts where asked");
        assert_eq!(nodes.last(), Some(&id(to)), "and ends where asked");
        assert_eq!(
            *edges,
            nodes.len() - 1,
            "hop count agrees with the node list"
        );
        for window in nodes.windows(2) {
            assert!(
                related(m, window[0], window[1]),
                "{} and {} are consecutive on the path but not related",
                window[0],
                window[1]
            );
        }
    }

    // ---- path: the bound, and its report ------------------------------------

    #[test]
    fn a_node_is_reachable_from_itself_without_touching_the_budget() {
        // A zero-length path is a fact about the two arguments. Refusing to say it
        // because the budget cannot afford a search would make the bound the one
        // place in the module where the cheapest possible question is unanswerable.
        let m = both_ways(&chain(1, 4));
        let expected = PathOutcome::Found {
            nodes: vec![id(2)],
            edges: 0,
        };
        for bound in [None, Some(0usize), Some(1usize)] {
            let outcome = walk(&m, 2, 2, bound);
            assert_eq!(outcome, expected, "bound {bound:?}");
            assert!(outcome.is_found());
            assert_eq!(outcome.visited(), 0, "and it measured nothing");
        }
    }

    #[test]
    fn a_direct_edge_is_a_one_hop_path() {
        let m = both_ways(&[(1, 2)]);
        let outcome = walk(&m, 1, 2, Some(DEFAULT_MAX_VISITED));
        assert_is_a_path(&m, &outcome, 1, 2);
        assert_eq!(outcome.nodes(), Some(&[id(1), id(2)][..]));
    }

    #[test]
    fn a_path_is_the_shortest_one_and_not_the_first_one_found() {
        // 1-2-3-4-5, plus a shortcut 1 -> 5. A depth-first search finds the chain
        // and a greedy one takes it; the true answer from 1 to 5 is one hop.
        let mut pairs = chain(1, 5);
        pairs.push((1, 5));
        let m = both_ways(&pairs);
        let bound = Some(DEFAULT_MAX_VISITED);

        // Hand-computed: the shortcut is strictly shorter than the chain.
        assert_eq!(walk(&m, 1, 5, bound).nodes(), Some(&[id(1), id(5)][..]));
        // And where there is no shortcut, the chain is the answer.
        assert_eq!(
            walk(&m, 1, 4, bound).nodes(),
            Some(&[id(1), id(2), id(3), id(4)][..])
        );
        assert_eq!(
            walk(&m, 2, 4, bound).nodes(),
            Some(&[id(2), id(3), id(4)][..])
        );
        assert_is_a_path(&m, &walk(&m, 1, 5, bound), 1, 5);
        assert_is_a_path(&m, &walk(&m, 2, 4, bound), 2, 4);
    }

    #[test]
    fn a_reported_path_is_connected_at_every_hop() {
        // The property over a graph with shortcuts, a branch and a cycle, so a walk
        // that emitted a plausible-looking but unsupported step would fail.
        let mut pairs = chain(1, 6);
        pairs.push((1, 4));
        pairs.push((4, 6));
        pairs.push((6, 1)); // and a cycle, so the shortest route is not a line
        let m = both_ways(&pairs);
        let bound = Some(DEFAULT_MAX_VISITED);

        for from in 1..=6u32 {
            for to in 1..=6u32 {
                assert_is_a_path(&m, &walk(&m, from, to, bound), from, to);
            }
        }
    }

    #[test]
    fn a_disconnected_pair_reports_exhausted_and_not_a_path() {
        // The exact failure the return type exists for. The predecessor's
        // `Ok(None)` was this, and it was also what a truncated search returned, so
        // "these two symbols are unrelated" was a claim the index could not stand
        // behind.
        let m = both_ways(&[(1, 2), (7, 8)]);
        let outcome = walk(&m, 1, 8, Some(DEFAULT_MAX_VISITED));
        assert_eq!(
            outcome,
            PathOutcome::Exhausted {
                visited: 2,
                truncated: false
            },
            "an exhausted component is a fact, not a budget"
        );
        assert!(!outcome.is_found());
        assert!(!outcome.is_truncated());
        assert_eq!(outcome.nodes(), None, "and not a path with no nodes in it");
    }

    #[test]
    fn the_visited_bound_is_enforced_and_reported() {
        // A 40-node chain and a bound of 5. The target is nowhere near, so the walk
        // stops at the bound — and says so, which is the whole point.
        let m = both_ways(&chain(1, 40));
        assert_eq!(
            walk(&m, 1, 40, Some(5)),
            PathOutcome::Exhausted {
                visited: 5,
                truncated: true
            }
        );
        assert!(walk(&m, 1, 40, Some(5)).is_truncated());

        // Never over-reporting what it was allowed to touch.
        for bound in [1usize, 2, 7, 39] {
            match walk(&m, 1, 40, Some(bound)) {
                PathOutcome::Exhausted { visited, truncated } => {
                    assert!(truncated, "a budget of {bound} did not report truncation");
                    assert!(
                        visited <= bound,
                        "visited {visited} nodes past a budget of {bound}"
                    );
                }
                PathOutcome::Found { .. } => {
                    panic!("a {bound}-node budget must not find a 39-hop path")
                }
            }
        }
    }

    #[test]
    fn a_target_found_at_the_bound_is_still_a_path() {
        // The asymmetry that makes the bound safe to use. 1-2-3-4-5 is four hops
        // and touches five nodes, so a bound of exactly five has to find it even
        // though the fifth node is the last the budget allows. Reporting
        // `Exhausted` here would claim "no route" for a route the walk had already
        // proved, which is the failure in its worst form.
        let m = both_ways(&chain(1, 5));
        let outcome = walk(&m, 1, 5, Some(5));
        assert_is_a_path(&m, &outcome, 1, 5);
        assert!(outcome.is_found());
        assert!(!outcome.is_truncated());
    }

    #[test]
    fn a_generous_bound_reports_no_truncation_for_the_same_question() {
        // The contrast that proves the two tests above are about the bound and not
        // about the graph: identical question, identical graph, different budget,
        // different report. The target is genuinely unreachable here — a separate
        // component — so the only thing that can decide the outcome is the budget.
        let mut pairs = chain(1, 40);
        pairs.push((90, 91));
        let m = both_ways(&pairs);

        assert_eq!(
            walk(&m, 1, 90, Some(5)),
            PathOutcome::Exhausted {
                visited: 5,
                truncated: true
            }
        );
        assert_eq!(
            walk(&m, 1, 90, Some(DEFAULT_MAX_VISITED)),
            PathOutcome::Exhausted {
                visited: 40,
                truncated: false
            },
            "with room to spare the same question is a fact about the graph"
        );
    }

    #[test]
    fn the_default_bound_is_the_one_the_reference_hid() {
        // The sharpest form of the whole argument, at the predecessor's own number:
        // 20,001 nodes in a chain, so the shortest route touches exactly one more
        // node than `DEFAULT_MAX_VISITED` allows. Bounded, it cannot be found.
        // Unbounded, it is found, and it is 20,000 hops long.
        let length = DEFAULT_MAX_VISITED + 1;
        let m = both_ways(&chain(1, length as u32));

        let bounded = walk(&m, 1, length as u32, Some(DEFAULT_MAX_VISITED));
        assert!(bounded.is_truncated(), "{bounded:?}");
        assert_eq!(bounded.visited(), DEFAULT_MAX_VISITED);

        // Unbounded is available, but only by writing it down. That is the
        // difference between a policy and a bug.
        let unbounded = walk(&m, 1, length as u32, None);
        assert_is_a_path(&m, &unbounded, 1, length as u32);
        assert_eq!(
            unbounded.nodes().map(<[EntityId]>::len),
            Some(length),
            "a chain of {length} nodes has {length} nodes on its route"
        );
    }

    #[test]
    fn a_self_loop_does_not_stop_the_search() {
        // Against the inner walk, because the fixture cannot come from a matrix:
        // `add_edge` refuses a self-edge, so the only way to test that a self-loop
        // is survivable is to hand the walk a neighbour function that emits one.
        let edges: Vec<(u32, u32)> = vec![(1, 2), (2, 2), (2, 3), (3, 1), (3, 4)];
        let neighbours = |slot: u32| -> Vec<u32> {
            let mut out: Vec<u32> = edges
                .iter()
                .filter(|(from, _)| *from == slot)
                .map(|(_, to)| *to)
                .collect();
            out.sort_unstable();
            out.dedup();
            out
        };

        let outcome = bfs(1, 4, Some(DEFAULT_MAX_VISITED), neighbours);
        assert_is_a_path(&both_ways(&chain(1, 4)), &outcome, 1, 4);
        let nodes = outcome.nodes().expect("a path");
        assert!(
            nodes.contains(&id(2)) && nodes.contains(&id(3)),
            "a route with a cycle in it still has to be a route: {nodes:?}"
        );

        // A self-loop at the target cannot strand the search either.
        let mut with_tail = edges.clone();
        with_tail.push((4, 4));
        let tail = |slot: u32| -> Vec<u32> {
            let mut out: Vec<u32> = with_tail
                .iter()
                .filter(|(from, _)| *from == slot)
                .map(|(_, to)| *to)
                .collect();
            out.sort_unstable();
            out.dedup();
            out
        };
        assert!(bfs(1, 4, Some(DEFAULT_MAX_VISITED), tail).is_found());
    }

    #[test]
    fn a_cycle_terminates_and_the_shortest_route_ignores_the_long_way_round() {
        // 1 -> 2 -> 3 -> 1, so every pair is reachable two ways. The walk must stop
        // at the first arrival, or a ring would report the route the long way round.
        let m = both_ways(&[(1, 2), (2, 3), (3, 1)]);
        let bound = Some(DEFAULT_MAX_VISITED);
        assert_eq!(walk(&m, 1, 2, bound).nodes(), Some(&[id(1), id(2)][..]));
        assert_eq!(walk(&m, 3, 1, bound).nodes(), Some(&[id(3), id(1)][..]));
        assert_is_a_path(&m, &walk(&m, 1, 2, bound), 1, 2);
    }

    // ---- path: direction, scope, channels -----------------------------------

    #[test]
    fn the_search_is_directed_unless_asked_otherwise() {
        // 2 calls 1, recorded both ways: `Callees[2] = {1}` and `Callers[1] = {2}`.
        // Reading `Callees` alone in the propagation direction, 1 cannot reach its
        // caller 2 — that is the answer to "what does this symbol call". Asking for
        // `Undirected` puts the caller back, which is the predecessor's navigation
        // question.
        let m = both_ways(&[(2, 1)]);
        let bound = Some(DEFAULT_MAX_VISITED);
        let calls = [Channel::Callees];

        let directed = shortest_path(
            &m,
            id(1),
            id(2),
            &calls,
            FLOOR,
            Direction::Propagation,
            bound,
        );
        assert!(
            !directed.is_found(),
            "1 calls nothing, so it reaches no caller in the dependency direction"
        );
        assert!(!directed.is_truncated());

        let navigable = shortest_path(
            &m,
            id(1),
            id(2),
            &calls,
            FLOOR,
            Direction::Undirected,
            bound,
        );
        assert_eq!(navigable.nodes(), Some(&[id(1), id(2)][..]));
        assert_is_a_path(&m, &navigable, 1, 2);
    }

    #[test]
    fn passing_every_channel_makes_the_direction_moot() {
        // `Channel::ALL` holds each channel's inverse, so the forward read already
        // covers both halves. Two spellings of one question, which must agree.
        let m = both_ways(&[(2, 1), (2, 3)]);
        let bound = Some(DEFAULT_MAX_VISITED);
        let via_all = shortest_path(
            &m,
            id(1),
            id(3),
            &Channel::ALL,
            FLOOR,
            Direction::Propagation,
            bound,
        );
        let via_inverse = shortest_path(
            &m,
            id(1),
            id(3),
            &[Channel::Callees],
            FLOOR,
            Direction::Undirected,
            bound,
        );
        assert!(via_all.is_found(), "{via_all:?}");
        assert_eq!(via_all, via_inverse, "one question, two spellings");
    }

    #[test]
    fn a_one_way_edge_is_not_made_symmetric_by_asking_for_it() {
        // The mirror does not exist, so there is nothing to read. Asking for the
        // undirected view is a request, not a repair: reporting half a relationship
        // is better than a graph the store never recorded.
        let m = one_way(&[(1, 2)]);
        let bound = Some(DEFAULT_MAX_VISITED);
        assert!(
            shortest_path(
                &m,
                id(1),
                id(2),
                &[Channel::Callees],
                FLOOR,
                Direction::Propagation,
                bound
            )
            .is_found(),
            "the stored direction still works"
        );
        let backwards = shortest_path(
            &m,
            id(2),
            id(1),
            &[Channel::Callees],
            FLOOR,
            Direction::Undirected,
            bound,
        );
        assert!(
            !backwards.is_found(),
            "and the missing mirror is still missing: {backwards:?}"
        );
        assert!(
            !backwards.is_truncated(),
            "which is a fact about the graph, not a budget"
        );
    }

    #[test]
    fn a_below_floor_edge_is_not_a_route() {
        // The claim being made is "these symbols are connected", and a dynamic
        // dispatch site is not evidence of that. Same rule, and the same reason, as
        // `partition_by_confidence` keeping it as a caveat instead.
        let mut m = InfluenceMatrix::new();
        m.add_edge(
            id(1),
            id(2),
            Channel::Callers,
            speculative().base_confidence(),
            speculative(),
        )
        .expect("edge");
        let channels = [Channel::Callers];
        let bound = Some(DEFAULT_MAX_VISITED);

        let at_floor = shortest_path(
            &m,
            id(1),
            id(2),
            &channels,
            FLOOR,
            Direction::Propagation,
            bound,
        );
        assert!(!at_floor.is_found(), "{at_floor:?}");
        assert!(!at_floor.is_truncated());

        // With the floor lowered it is a route, so the exclusion is the floor and
        // not something about the edge itself.
        let below = shortest_path(
            &m,
            id(1),
            id(2),
            &channels,
            0.0,
            Direction::Propagation,
            bound,
        );
        assert_eq!(below.nodes(), Some(&[id(1), id(2)][..]));
    }

    #[test]
    fn the_answer_does_not_depend_on_the_order_the_channels_are_given_in() {
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, evidence())
            .expect("edge");
        m.add_symmetric(id(2), id(3), Channel::TypeUsers, 1.0, evidence())
            .expect("edge");
        let bound = Some(DEFAULT_MAX_VISITED);

        let mut channels = vec![Channel::Callees, Channel::TypeUsers, Channel::Tests];
        let forward = shortest_path(
            &m,
            id(1),
            id(3),
            &channels,
            FLOOR,
            Direction::Undirected,
            bound,
        );
        assert_is_a_path(&m, &forward, 1, 3);

        for _ in 0..8 {
            channels.reverse();
            channels.rotate_left(1);
            assert_eq!(
                shortest_path(
                    &m,
                    id(1),
                    id(3),
                    &channels,
                    FLOOR,
                    Direction::Undirected,
                    bound
                ),
                forward,
                "channel order must not reach the answer"
            );
        }
    }

    #[test]
    fn an_id_outside_the_key_space_has_no_route() {
        // `to_bits` refuses to narrow past 31 bits, so no edge in the matrix can name
        // one. Exhaustion, not truncation: this is a fact about the graph.
        let m = both_ways(&chain(1, 5));
        let wide = EntityId::new(2, 5);
        assert_eq!(wide.to_bits(), None);
        let bound = Some(DEFAULT_MAX_VISITED);

        for (from, to) in [(wide, id(3)), (id(3), wide), (wide, id(1))] {
            assert_eq!(
                shortest_path(
                    &m,
                    from,
                    to,
                    &Channel::ALL,
                    FLOOR,
                    Direction::Undirected,
                    bound
                ),
                PathOutcome::Exhausted {
                    visited: 0,
                    truncated: false
                },
                "{from} -> {to}"
            );
        }
        // Except from itself, which costs no search and needs no matrix read.
        assert!(shortest_path(
            &m,
            wide,
            wide,
            &Channel::ALL,
            FLOOR,
            Direction::Undirected,
            bound
        )
        .is_found());
    }

    #[test]
    fn an_empty_matrix_reports_exhausted_without_truncating() {
        // `visited` is 1, not 0: the source was visited, and it is where every node
        // the walk *could* have reached would have come from.
        let m = InfluenceMatrix::new();
        assert_eq!(
            walk(&m, 1, 2, Some(DEFAULT_MAX_VISITED)),
            PathOutcome::Exhausted {
                visited: 1,
                truncated: false
            }
        );
        // And with no channels at all — the `BodyChange` case, where nothing
        // outside the file can observe a body edit — the queue drains at once, so
        // this is a fact about the graph rather than a budget.
        let untouchable = shortest_path(
            &both_ways(&chain(1, 5)),
            id(1),
            id(5),
            &[],
            FLOOR,
            Direction::Undirected,
            Some(DEFAULT_MAX_VISITED),
        );
        assert_eq!(
            untouchable,
            PathOutcome::Exhausted {
                visited: 1,
                truncated: false
            },
            "no channels, nothing to traverse, and no truncation to report"
        );
        assert_eq!(
            shortest_path_anywhere(&m, id(1), id(2), Some(DEFAULT_MAX_VISITED)),
            PathOutcome::Exhausted {
                visited: 1,
                truncated: false
            }
        );
    }

    // ---- god nodes -----------------------------------------------------------

    #[test]
    fn god_nodes_rank_by_descending_degree() {
        // A hub on a five-leaf star, against two disconnected pairs.
        let mut pairs = star(1, 5);
        pairs.extend([(90, 91), (95, 96)]);
        let m = both_ways(&pairs);
        let mut nodes = ids(1..7);
        nodes.extend(ids(90..92));
        nodes.extend(ids(95..97));

        let ranked = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert_eq!(ranked.len(), nodes.len(), "{ranked:?}");
        assert_eq!(ranked[0].id, id(1), "the hub is the hub");
        assert_eq!(ranked[0].degree, 5, "five leaves, however they were stored");
        assert!(
            ranked.windows(2).all(|w| w[0].degree >= w[1].degree),
            "{ranked:?}"
        );
        // And the tail is the two disconnected pairs, in ascending id order.
        assert_eq!(
            ranked[1..].iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![
                id(2),
                id(3),
                id(4),
                id(5),
                id(6),
                id(90),
                id(91),
                id(95),
                id(96)
            ],
        );
    }

    #[test]
    fn a_degree_tie_is_broken_on_the_lowest_id() {
        // Two disjoint pairs: every member has degree one, so the whole graph is a
        // tie and only the tiebreak keeps the answer stable. This is the common case
        // in a real repository, not the corner one.
        let m = both_ways(&[(1, 2), (7, 8)]);
        let mut nodes = ids(1..3);
        nodes.extend(ids(7..9));

        let ranked = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert_eq!(
            ranked.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![id(1), id(2), id(7), id(8)],
            "equal degrees must come out in ascending id order"
        );

        // The other half of determinism, which has nothing to do with the tiebreak.
        let reversed: Vec<EntityId> = nodes.iter().rev().copied().collect();
        assert_eq!(
            god_nodes(&m, &reversed, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT),
            ranked
        );
    }

    #[test]
    fn a_relationship_is_counted_once_however_many_channels_record_it() {
        // The predecessor counted one increment per edge row per endpoint, so a
        // symmetric pair contributed 2 to each node and a three-channel pair
        // contributed 6. "Highest degree" was then a measure of how many kinds of
        // relationship the extractors agreed on, and adding a channel to the
        // taxonomy would have re-ranked the core of the repository.
        let mut wide = InfluenceMatrix::new();
        for channel in [Channel::Callees, Channel::TypeUsers, Channel::Tests] {
            wide.add_symmetric(id(1), id(2), channel, 1.0, evidence())
                .expect("edge");
        }
        let narrow = both_ways(&[(1, 2)]);

        let three_channels = god_nodes(
            &wide,
            &ids(1..3),
            &Channel::ALL,
            FLOOR,
            DEFAULT_GOD_NODE_LIMIT,
        );
        let one_channel = god_nodes(
            &narrow,
            &ids(1..3),
            &Channel::ALL,
            FLOOR,
            DEFAULT_GOD_NODE_LIMIT,
        );
        assert_eq!(three_channels, one_channel, "three channels, one neighbour");
        assert!(
            three_channels.iter().all(|n| n.degree == 1),
            "{three_channels:?}"
        );

        // And the two directional halves are still reported apart, because
        // "everything routes through this" and "this reaches everything" are
        // different claims. One half per inverse pair, or the halves coincide —
        // which is exactly the trap `Channel::ALL` walks into, and the reason the
        // assertion below does not use it.
        let two = both_ways(&[(1, 2), (1, 3)]);
        let calls = [Channel::Callees];
        let ranked = god_nodes(&two, &ids(1..4), &calls, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        let caller = ranked.iter().find(|n| n.id == id(1)).expect("1 is a hub");
        let callee = ranked.iter().find(|n| n.id == id(2)).expect("2 is ranked");
        assert_eq!((caller.out_degree, caller.in_degree), (2, 0));
        assert_eq!(callee.out_degree, 0);
        assert_eq!(callee.in_degree, 1);
        assert_eq!(caller.degree, 2);
        assert_eq!(callee.degree, 1);

        // Under `Channel::ALL` the degree is still right — it is a union, so a
        // relationship cannot be double-counted — and only the split degenerates.
        let both_halves = god_nodes(
            &two,
            &ids(1..4),
            &Channel::ALL,
            FLOOR,
            DEFAULT_GOD_NODE_LIMIT,
        );
        assert_eq!(
            both_halves.iter().map(|n| n.degree).collect::<Vec<_>>(),
            ranked.iter().map(|n| n.degree).collect::<Vec<_>>(),
            "the degree is a union, so it survives the doubled read"
        );
    }

    #[test]
    fn god_nodes_exclude_nodes_with_no_relationships() {
        // The reference filtered `degree > 0`, and it was right to: on a sparse graph
        // a top-N list filled with id-ordered isolates is a ranking that carries no
        // information at all.
        let m = both_ways(&[(1, 2)]);
        let mut nodes = ids(1..3);
        nodes.extend(ids(50..55));

        let ranked = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert_eq!(ranked.len(), 2, "{ranked:?}");
        assert!(ranked.iter().all(|n| n.degree > 0));
        assert_eq!(
            ranked.iter().map(|n| n.id).collect::<Vec<_>>(),
            vec![id(1), id(2)]
        );
    }

    #[test]
    fn an_empty_graph_has_no_god_nodes() {
        let m = InfluenceMatrix::new();
        assert!(god_nodes(&m, &[], &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT).is_empty());
        assert!(god_nodes(
            &m,
            &ids(1..10),
            &Channel::ALL,
            FLOOR,
            DEFAULT_GOD_NODE_LIMIT
        )
        .is_empty());
        // Not even one. A ranking that fell back to "the lowest ids" would be a
        // ranking invented to fill a quota.
        assert!(
            god_nodes(&m, &ids(1..10), &Channel::ALL, FLOOR, 3).is_empty(),
            "no relationships, no ranking"
        );
    }

    #[test]
    fn the_limit_caps_the_list_without_reordering_it() {
        let mut pairs = star(1, 6);
        pairs.push((20, 21));
        pairs.push((30, 31));
        let m = both_ways(&pairs);
        let mut nodes = ids(1..8);
        nodes.extend(ids(20..22));
        nodes.extend(ids(30..32));

        let all = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, usize::MAX);
        let capped = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, 3);
        assert_eq!(all.len(), nodes.len());
        assert_eq!(
            capped,
            all[..3].to_vec(),
            "a cap is a prefix of the ranking, not a different ranking"
        );
        assert_eq!(capped[0].id, id(1), "and the hub survives the cap");
        assert!(
            god_nodes(&m, &nodes, &Channel::ALL, FLOOR, 0).is_empty(),
            "a limit of zero lists nothing"
        );
    }

    #[test]
    fn god_nodes_ignore_edges_leaving_the_node_set() {
        // 1-2 inside the scope, 2-3 outside it. A score over a set the caller chose
        // must not change because an edge happens to leave that set.
        let m = both_ways(&chain(1, 3));
        let inside = god_nodes(&m, &ids(1..3), &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert_eq!(inside.len(), 2);
        assert!(inside.iter().all(|n| n.id != id(3)));
        assert!(inside.iter().all(|n| n.degree == 1));

        // Adding 3 to the scope raises 2's degree, which is the point of choosing a
        // scope.
        let wider = god_nodes(&m, &ids(1..4), &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        let middle = wider.iter().find(|n| n.id == id(2)).expect("2 is related");
        assert_eq!(middle.degree, 2);
    }

    #[test]
    fn god_nodes_are_the_same_on_every_run_and_for_every_input_order() {
        let mut pairs = clique(1, 5);
        pairs.extend(chain(20, 4));
        pairs.push((5, 20));
        let m = both_ways(&pairs);
        let nodes = ids(1..25);
        let first = god_nodes(&m, &nodes, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert!(!first.is_empty());

        for _ in 0..8 {
            assert_eq!(
                god_nodes(&m, &nodes, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT),
                first,
                "runs must not drift"
            );
        }
        let mut reversed = nodes.clone();
        reversed.reverse();
        assert_eq!(
            god_nodes(&m, &reversed, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT),
            first,
            "and neither must the order the nodes arrived in"
        );
        // A repeated id must not fold a duplicate neighbour into a higher degree.
        let mut duplicated = nodes.clone();
        duplicated.extend(nodes.iter().take(5).copied());
        assert_eq!(
            god_nodes(
                &m,
                &duplicated,
                &Channel::ALL,
                FLOOR,
                DEFAULT_GOD_NODE_LIMIT
            ),
            first,
            "a node named twice is one node"
        );
    }

    #[test]
    fn god_nodes_are_reported_per_community() {
        // Two cliques of different sizes, which clustering keeps apart. The ranking
        // inside each is the graph-wide ranking restricted to it, which is what
        // makes the two comparable.
        let m = both_ways(&{
            let mut pairs = clique(1, 5);
            pairs.extend(clique(20, 3));
            pairs
        });
        let mut nodes = ids(1..6);
        nodes.extend(ids(20..23));
        let communities = crate::cluster::louvain(&m, &nodes);
        assert_eq!(communities.len(), nodes.len(), "every node is placed");

        let per_community = god_nodes_per_community(
            &m,
            &communities,
            &Channel::ALL,
            FLOOR,
            DEFAULT_GOD_NODE_LIMIT,
        );
        assert_eq!(
            per_community.len(),
            2,
            "one entry per community with a candidate"
        );

        // Every member appears exactly once across the groups, so the partition is
        // still a partition once it has been ranked.
        let mut placed: Vec<EntityId> = per_community
            .values()
            .flat_map(|group| group.iter().map(|n| n.id))
            .collect();
        placed.sort_unstable();
        assert_eq!(placed, nodes, "{per_community:?}");

        // Ranked within itself, and ascending id inside a clique because a clique is
        // a total tie on degree.
        for (community, group) in &per_community {
            assert!(
                group.windows(2).all(|w| w[0].degree >= w[1].degree),
                "{community}: {group:?}"
            );
            assert!(
                group.windows(2).all(|w| w[0].id < w[1].id),
                "{community}: {group:?}"
            );
        }

        // A group capped to one is a prefix of the same group capped to five.
        let capped = god_nodes_per_community(&m, &communities, &Channel::ALL, FLOOR, 1);
        for (community, group) in &capped {
            assert_eq!(
                group,
                &per_community[community][..1],
                "{community}: a cap is a prefix"
            );
        }

        // A community with nothing related in it contributes nothing rather than an
        // empty entry, which would read as "nothing was found here" instead of
        // "there is nothing here".
        let mut lonely = communities.clone();
        lonely.insert(id(999), *communities.values().next().expect("a community"));
        let with_isolate =
            god_nodes_per_community(&m, &lonely, &Channel::ALL, FLOOR, DEFAULT_GOD_NODE_LIMIT);
        assert_eq!(
            with_isolate.values().map(Vec::len).sum::<usize>(),
            placed.len(),
            "an isolated symbol adds no god node"
        );
        assert!(
            god_nodes_per_community(&m, &Communities::new(), &Channel::ALL, FLOOR, 4).is_empty()
        );
    }

    // ---- centrality ----------------------------------------------------------

    #[test]
    fn a_star_puts_all_of_its_betweenness_in_the_hub() {
        // Hand-computed: the hub lies on the shortest path for all C(5,2) = 10
        // leaf pairs, which is every pair there is, so it scores exactly 1.0 and
        // each leaf scores zero.
        let m = both_ways(&star(1, 5));
        let report = centrality(&m, &ids(1..7), &Channel::ALL, FLOOR, 1, None);
        assert!(!report.is_truncated());
        assert_eq!(report.roots_scanned(), 6);
        assert_eq!(report.scores().len(), 6);

        let hub = report
            .scores()
            .iter()
            .find(|c| c.id == id(1))
            .expect("the hub");
        assert!(
            (hub.betweenness - 1.0).abs() < 1e-9,
            "got {}",
            hub.betweenness
        );
        for leaf in 2..=6u32 {
            let c = report
                .scores()
                .iter()
                .find(|c| c.id == id(leaf))
                .expect("a leaf");
            assert!(c.betweenness.abs() < 1e-9, "leaf {leaf}: {}", c.betweenness);
        }
        assert_eq!(report.scores()[0].id, id(1), "and the hub ranks first");
    }

    #[test]
    fn a_chain_has_betweenness_only_in_its_interior() {
        // 1-2-3-4. Node 2 lies on the shortest path for the pairs (1,3) and (1,4);
        // node 3 for (1,4) and (2,4). Neither endpoint is ever between anything,
        // which is what the `w != root` guard in the accumulation buys.
        let m = both_ways(&chain(1, 4));
        let report = centrality(&m, &ids(1..5), &Channel::ALL, FLOOR, 1, None);
        let betweenness = |n: u32| {
            report
                .scores()
                .iter()
                .find(|c| c.id == id(n))
                .expect("a node")
                .betweenness
        };
        assert!(
            betweenness(1).abs() < 1e-9,
            "an endpoint is not between anything"
        );
        assert!(betweenness(4).abs() < 1e-9);
        // Two of the three possible pairs, so 2/3.
        assert!(
            (betweenness(2) - 2.0 / 3.0).abs() < 1e-9,
            "got {}",
            betweenness(2)
        );
        assert!(
            (betweenness(3) - 2.0 / 3.0).abs() < 1e-9,
            "got {}",
            betweenness(3)
        );
    }

    #[test]
    fn a_clique_has_no_betweenness() {
        // Every pair is adjacent, so no node is ever interior to a shortest path.
        // This is the test an off-by-one in the accumulation would fail.
        let m = both_ways(&clique(1, 5));
        let report = centrality(&m, &ids(1..6), &Channel::ALL, FLOOR, 1, None);
        assert!(
            report.scores().iter().all(|c| c.betweenness.abs() < 1e-9),
            "{:?}",
            report.scores()
        );
    }

    #[test]
    fn betweenness_is_normalised_into_the_unit_interval() {
        let mut pairs = clique(1, 4);
        pairs.extend(clique(10, 4));
        pairs.push((1, 10));
        pairs.extend(chain(30, 5));
        let m = both_ways(&pairs);
        let mut nodes = ids(1..5);
        nodes.extend(ids(10..14));
        nodes.extend(ids(30..35));

        let report = centrality(&m, &nodes, &Channel::ALL, FLOOR, 3, None);
        assert_eq!(report.scores().len(), nodes.len(), "every node is scored");
        for c in report.scores() {
            assert!(
                (0.0..=1.0).contains(&c.betweenness),
                "{} scored {}",
                c.id,
                c.betweenness
            );
        }
        // Best first, and the sort is a total order even at ties.
        assert!(report
            .scores()
            .windows(2)
            .all(|w| w[0].betweenness >= w[1].betweenness));
        assert!(
            report.scores().iter().any(|c| c.betweenness > 0.0),
            "{:?}",
            report.scores()
        );
    }

    #[test]
    fn too_few_nodes_for_a_betweenness_scores_zero_rather_than_nan() {
        // With two nodes there are no pairs that could avoid either of them, and the
        // usual denominator `(n-1)(n-2)/2` is zero. The answer is zero, not a
        // division by zero: a `NaN` in a ranking compares false against everything
        // and would sort wherever it happened to land.
        for size in 1..=2u32 {
            let m = both_ways(&chain(1, size));
            let report = centrality(&m, &ids_inclusive(1..=size), &Channel::ALL, FLOOR, 1, None);
            assert!(
                report.scores().iter().all(|c| c.betweenness == 0.0),
                "{size} nodes: {:?}",
                report.scores()
            );
        }
    }

    #[test]
    fn reach_grows_with_the_depth_bound() {
        // A chain of six, asking how much of it is within N hops. Hand-computable:
        // one hop from an endpoint of a chain reaches exactly one node.
        let m = both_ways(&chain(1, 6));
        let nodes = ids(1..7);
        let from_endpoint = |depth: u32| {
            centrality(&m, &nodes, &Channel::ALL, FLOOR, depth, None)
                .scores()
                .iter()
                .find(|c| c.id == id(1))
                .expect("an endpoint")
                .reach
        };
        assert!(
            from_endpoint(0).abs() < 1e-12,
            "zero hops reaches nothing but itself"
        );
        assert!(
            (from_endpoint(1) - 1.0 / 5.0).abs() < 1e-12,
            "got {}",
            from_endpoint(1)
        );
        assert!((from_endpoint(2) - 2.0 / 5.0).abs() < 1e-12);
        assert!(
            (from_endpoint(5) - 1.0).abs() < 1e-12,
            "five hops reaches the rest"
        );

        // Deeper is never less.
        let mut previous = -1.0;
        for depth in 0..8u32 {
            let now = from_endpoint(depth);
            assert!(
                now >= previous,
                "depth {depth} went backwards: {now} < {previous}"
            );
            previous = now;
        }
    }

    #[test]
    fn the_root_scan_is_bounded_and_the_skips_are_reported() {
        // Brandes is the one part of this module whose cost is not linear in the
        // graph, so the root count is the bound — and it is reported for the same
        // reason the path's visited count is.
        let m = both_ways(&{
            let mut pairs = clique(1, 5);
            pairs.extend(chain(20, 6));
            pairs
        });
        let mut nodes = ids(1..6);
        nodes.extend(ids(20..26));
        assert_eq!(nodes.len(), 11);

        let all = centrality(&m, &nodes, &Channel::ALL, FLOOR, 2, None);
        assert!(!all.is_truncated());
        assert_eq!(all.roots_scanned(), 11);
        assert_eq!(all.roots_skipped(), 0);

        let bounded = centrality(&m, &nodes, &Channel::ALL, FLOOR, 2, Some(4));
        assert!(bounded.is_truncated());
        assert_eq!(bounded.roots_scanned(), 4);
        assert_eq!(bounded.roots_skipped(), 7);
        // A bound above the node count is not a truncation, it is a loose bound.
        assert!(!centrality(&m, &nodes, &Channel::ALL, FLOOR, 2, Some(999)).is_truncated());

        // Skipping roots loses score and never invents it.
        for partial in bounded.scores() {
            let full = all
                .scores()
                .iter()
                .find(|c| c.id == partial.id)
                .expect("every node is still scored");
            assert!(
                partial.betweenness <= full.betweenness + 1e-12,
                "{}: {} > {}",
                partial.id,
                partial.betweenness,
                full.betweenness
            );
        }
        // Every node is still reported even with no roots scanned: the answer
        // covers the question that was asked.
        let none = centrality(&m, &nodes, &Channel::ALL, FLOOR, 2, Some(0));
        assert_eq!(none.scores().len(), nodes.len());
        assert!(none.is_truncated());
        assert!(none.scores().iter().all(|c| c.betweenness == 0.0));
    }

    #[test]
    fn centrality_is_the_same_on_every_run_and_for_every_input_order() {
        // Float addition is not associative, so an unspecified summation order in the
        // accumulation is a non-determinism a rerun would only expose when the two
        // runs happened to disagree on the hash seed.
        let m = both_ways(&{
            let mut pairs = clique(1, 5);
            pairs.extend(clique(10, 4));
            pairs.extend(chain(30, 4));
            pairs.push((5, 30));
            pairs.push((30, 11));
            pairs
        });
        let mut nodes = ids(1..6);
        nodes.extend(ids(10..14));
        nodes.extend(ids(30..34));

        let first = centrality(&m, &nodes, &Channel::ALL, FLOOR, 3, None);
        assert!(first.scores().iter().any(|c| c.betweenness > 0.0));
        for _ in 0..8 {
            assert_eq!(centrality(&m, &nodes, &Channel::ALL, FLOOR, 3, None), first);
        }

        let mut reversed = nodes.clone();
        reversed.reverse();
        assert_eq!(
            centrality(&m, &reversed, &Channel::ALL, FLOOR, 3, None),
            first,
            "reversed node order"
        );

        // Interleaved: neither ascending nor descending, and the shape a caller
        // collecting from a hash map would produce.
        let mut interleaved: Vec<EntityId> = Vec::with_capacity(nodes.len());
        let (low, high) = nodes.split_at(nodes.len() / 2);
        for (a, b) in low.iter().zip(high) {
            interleaved.push(*a);
            interleaved.push(*b);
        }
        interleaved.extend_from_slice(&nodes[nodes.len() / 2..]);
        assert_eq!(
            centrality(&m, &interleaved, &Channel::ALL, FLOOR, 3, None),
            first,
            "interleaved node order"
        );
    }

    #[test]
    fn an_empty_graph_has_no_centrality() {
        let m = InfluenceMatrix::new();
        let report = centrality(&m, &[], &Channel::ALL, FLOOR, 3, None);
        assert!(report.scores().is_empty());
        assert_eq!(report.roots_scanned(), 0);
        assert!(!report.is_truncated(), "there was nothing to skip");

        // Nodes with no edges are still nodes: each is scored zero, which is an
        // answer, and dropping them would leave the output no longer covering the
        // question that was asked.
        let isolated = centrality(&m, &ids(1..4), &Channel::ALL, FLOOR, 3, None);
        assert_eq!(isolated.scores().len(), 3);
        assert!(isolated
            .scores()
            .iter()
            .all(|c| c.betweenness == 0.0 && c.reach == 0.0));
    }

    #[test]
    fn a_below_floor_edge_makes_nothing_a_bridge() {
        // A guess is not evidence that a symbol sits between two others, so it must
        // not put a node in the middle of anything — nor make it central by making
        // the other two unreachable from it.
        let mut strong = InfluenceMatrix::new();
        strong
            .add_symmetric(id(1), id(2), Channel::Callees, 1.0, evidence())
            .expect("edge");
        strong
            .add_symmetric(id(2), id(3), Channel::Callees, 1.0, evidence())
            .expect("edge");

        let mut weak = InfluenceMatrix::new();
        weak.add_symmetric(id(1), id(2), Channel::Callees, 1.0, evidence())
            .expect("edge");
        weak.add_symmetric(
            id(2),
            id(3),
            Channel::Callees,
            speculative().base_confidence(),
            speculative(),
        )
        .expect("edge");

        let nodes = ids(1..4);
        let score = |m: &InfluenceMatrix, n: u32| {
            centrality(m, &nodes, &Channel::ALL, FLOOR, 4, None)
                .scores()
                .iter()
                .copied()
                .find(|c| c.id == id(n))
                .expect("in scope")
        };

        // Node 2 reaches both ends of the chain when the middle link is fact, and
        // only the one it is factually linked to when it is a guess.
        let solid = score(&strong, 2);
        let dashed = score(&weak, 2);
        assert!((solid.reach - 1.0).abs() < 1e-12, "got {}", solid.reach);
        assert!(
            (dashed.reach - 0.5).abs() < 1e-12,
            "the guess is not traversed, so only the real link counts: {}",
            dashed.reach
        );
        assert_eq!(score(&weak, 3).reach, 0.0, "and the far end is unreachable");

        // The bridge claim: with three nodes there is exactly one pair, and node 2 lies
        // on the route for all of it once both links are fact — and on none of it
        // once one stops counting.
        assert!(
            (solid.betweenness - 1.0).abs() < 1e-9,
            "got {}",
            solid.betweenness
        );
        assert_eq!(dashed.betweenness, 0.0);
    }
}
