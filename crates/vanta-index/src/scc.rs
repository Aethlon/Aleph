//! Import cycles: which symbols cannot be changed one at a time.
//!
//! ## What the pass answers
//!
//! An import cycle is a set of symbols where every one of them depends on
//! another: `a` imports `b`, `b` imports `c`, `c` imports `a`. Nothing in the
//! set can be edited in isolation without the rest of it becoming wrong, and no
//! topological ordering of the build will get past it. It is also the one
//! structural defect in a dependency graph that a reader can *act* on. Everything
//! else this pass could reasonably report — a high fan-out, a long chain, a wide
//! interface — is a smell; a cycle is a proof that something has to be broken.
//!
//! That is why this module has almost no tolerance for a wrong answer. A missed
//! cycle is invisible, which is bad but quiet. A cycle that is reported and does
//! not exist sends an agent to restructure correct code, and the agent has no way
//! to tell the difference between the two. So the properties this is built
//! around are structural rather than numerical: every node lands in exactly one
//! component, a component with one member is a cycle only if it carries a
//! self-edge, and the same graph produces the same list in the same order on
//! every run.
//!
//! ## Tarjan, and why it is spelled out longhand
//!
//! Tarjan rather than Kosaraju or Gabow. Kosaraju needs the transpose, which
//! means a second adjacency structure built from a channel the matrix can only
//! answer by a linear scan ([`InfluenceMatrix::subjects_on`]) — the exact cost
//! this crate exists to avoid, since it turns a set read into a whole-index walk.
//! Gabow's path-based variant is genuinely the nicer algorithm and is not used
//! here: its two stacks make the "is this node still open" test a search rather
//! than a flag, and it is much harder to read back as Tarjan's lowlink
//! invariant. Tarjan needs one pass, one adjacency, and no auxiliary graph.
//!
//! The recursion is iterative and that is not a style preference. A recursive
//! Tarjan spends one machine frame per level of the depth-first walk, and the
//! depth of that walk on a real import graph is the depth of the import chain —
//! a monorepo with a 200,000-symbol spine of `use` statements has one.
//! `a_two_hundred_thousand_deep_chain_does_not_overflow_the_stack` builds
//! exactly that and finishes, and
//! `the_pass_holds_no_frame_per_level_so_a_tiny_stack_suffices` is the sharper
//! form of the claim, and the one worth believing: it runs the same 200,000-deep
//! walk on a thread given a 256 KiB stack, where recursion measures out at
//! needing over 256 MiB. The depth is a vector length, not a call depth.
//!
//! ## Direction
//!
//! The projection is read **forwards** off the matrix, in the direction the
//! extractor saw the edge, which is the direction *depends on*: a call is stored
//! caller ? callee, so `objects_on(Channel::Callees, caller)` hands back the
//! things the caller depends on. Reversing that would not merely relabel the
//! answer, it would change it — a directed graph and its transpose have the same
//! cycles, but a *mixture* of the two is a different graph, and Tarjan on the
//! mixture finds components that exist in neither.
//!
//! The trap this creates is that the store writes a relationship twice, under a
//! channel and under that channel's inverse ([`InfluenceMatrix::add_symmetric`]).
//! So asking for `Callees` and `Callers` in the same pass does not "cover more
//! ground" — it reads every relationship both ways, and a plain import chain
//! comes back as one component containing every symbol in it. That is a
//! legitimate question, but it is the connected-components question, not the
//! import-cycle one, so [`inverse_pairs`] names the channels responsible rather
//! than leaving the footgun undocumented. See
//! `reading_an_inverse_pair_reads_both_directions`.
//!
//! ## Self-edges
//!
//! [`InfluenceMatrix::add_edge`] refuses a self-edge — containment makes every
//! symbol depend on itself, and letting that through would put the seed of every
//! traversal inside its own frontier — so a self-loop cannot arrive from a
//! matrix. It can arrive from a store scan or from a caller's own edge list, and
//! the pass handles it in both constructors rather than assuming the matrix's
//! refusal on its behalf. A self-loop is the one cycle of size one: a singleton
//! component is cyclic if and only if its node carries one.
//!
//! ## Identity
//!
//! A component is named by its lowest member id ([`CycleId`]), which is stable
//! for as long as the component is: adding a symbol with a lower id renames it,
//! but a rebuild that discovers the same cycle reproduces the same name. The
//! alternative — a dense ordinal, the way `cluster::CommunityId` names a
//! community — is
//! cheaper but is a function of the whole run, so a caller that stored one last
//! week cannot resolve it today. The cost of stability is eight bytes per cycle,
//! which is nothing next to the member list.
//!
//! ## What is not here
//!
//! No edge cap. The predecessor truncated a pass at 250,000 edges and documented
//! a `truncated` flag that it never returned, so a caller reading a large
//! repository got a silently wrong answer and no way to know. Here the graph is
//! the resident [`InfluenceMatrix`], already bounded by the budget tier, so the
//! pass is O(V+E) over data that is already in memory and there is nothing to
//! bound. [`SccGraph::edge_count`] exists for a caller that wants the number in
//! a log line, which is the honest use of it.
//!
//! No persistence. The store is authoritative and every index in this crate is
//! derived from it, so a cycle table would be a fourth copy of something
//! [`crate::store`] can rebuild. [`CycleStore`] is the in-memory form: cheap to
//! query per node, rebuilt with the rest of the index.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;

use vanta_core::{Channel, EntityId};

use crate::influence::InfluenceMatrix;

/// Marks a node the walk has not reached.
///
/// `u32::MAX` rather than an `Option`: the array this feeds is indexed once per
/// visit and once per edge, and a sentinel keeps the hot loop a plain load and
/// compare. It is a valid dense index in principle, so it is only ever compared
/// — never used as one.
const UNVISITED: u32 = u32::MAX;

/// The stable identity of one cyclic component.
///
/// Anchored on the component's lowest member id. Rebuilding a store over
/// unchanged code reproduces every [`CycleId`]; a cycle that gains a member with
/// a lower id is renamed, which is the intended behaviour rather than a
/// limitation — the name has to keep meaning "the lowest symbol in this cycle"
/// or a stored id would resolve to a different set.
///
/// Derives [`Ord`] by the wrapped id, so sorting a list of cycles is sorting them
/// by their lowest member with no accessor call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CycleId(EntityId);

impl CycleId {
    /// Anchor a cycle on a member. Callers pass the *lowest* one.
    pub const fn new(anchor: EntityId) -> Self {
        CycleId(anchor)
    }

    /// The member this cycle is named for.
    pub const fn anchor(self) -> EntityId {
        self.0
    }

    /// The lowest member of `members`, or `None` if there are none.
    ///
    /// `None` rather than a placeholder: the predecessor formatted an empty
    /// component as `scc:`, which is a real string that two *different* empty
    /// components would both produce. An empty component has no anchor, and the
    /// honest answer is that it cannot be named.
    pub fn of(members: &[EntityId]) -> Option<Self> {
        members.iter().copied().min().map(CycleId)
    }
}

impl fmt::Display for CycleId {
    /// Formatted as `scc:<anchor>` to represent the strongly connected component.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "scc:{}", self.0)
    }
}

/// One strongly-connected component of the dependency projection.
///
/// Members are ascending. A component of one member is *not* evidence of a
/// cycle — every acyclic graph is entirely components of one member — and the
/// distinction is carried by [`CycleStore::is_cyclic`], which consults the
/// self-edge set, rather than by anything on this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrongComponent {
    /// The component's lowest member. Equal to `members[0]`.
    pub cycle_id: CycleId,
    /// Every member, ascending. Non-empty.
    pub members: Vec<EntityId>,
}

impl StrongComponent {
    /// Build from a non-empty member list, sorting it and naming it.
    ///
    /// The one place a component's internal consistency is established, so
    /// `cycle_id == members[0]` cannot drift from the list it claims to name.
    fn of(mut members: Vec<EntityId>) -> Self {
        members.sort_unstable();
        let cycle_id = CycleId::new(
            *members
                .first()
                .expect("tarjan closes a component onto its own root, so it is never empty"),
        );
        StrongComponent { cycle_id, members }
    }
}

/// One level of the explicit call stack that replaces the recursion.
struct Frame {
    /// Dense slot of the node whose adjacency is being walked.
    node: u32,
    /// Index into [`SccGraph::targets`] of the next neighbour to visit.
    ///
    /// Carrying the cursor *in the frame* is what makes the lowlink propagation
    /// correct. A frame that remembered only its node would have to re-derive
    /// where it had got to, and the moment it did, the parent that receives the
    /// child on return would be the wrong one.
    cursor: usize,
}

/// A directed dependency projection, stored as a compressed sparse row.
///
/// Built once per pass rather than re-derived per node: the walk below is
/// `O(V + E)` and every step of it is an index into one of these four vectors,
/// so there is no hash lookup anywhere in the algorithm.
///
/// Direction is *depends on*: `targets[source]` holds the symbols `source`
/// depends on. See the module docs for why that is the stored direction and what
/// happens if it is read the other way.
pub struct SccGraph {
    /// Dense slot to entity id, strictly ascending.
    nodes: Vec<EntityId>,
    /// Row `i` spans `targets[offsets[i]..offsets[i + 1]]`. Always
    /// `nodes.len() + 1` long.
    offsets: Vec<usize>,
    /// Targets, ascending within each row and de-duplicated.
    targets: Vec<u32>,
    /// Nodes carrying an edge to themselves.
    ///
    /// A `BTreeSet`, not a `RoaringBitmap`: self-edges are rare, and the
    /// compact bitmap could not hold a node whose id does not narrow to the key
    /// space, which would silently drop exactly the ids most worth reporting.
    self_loops: BTreeSet<EntityId>,
}

impl SccGraph {
    /// The graph on `nodes` with `edges` between them.
    ///
    /// An edge is kept only when *both* its endpoints are in `nodes`. A cycle
    /// through a symbol the caller left out of scope is a claim about a
    /// subgraph the caller did not ask about, and reporting it would mean the
    /// answer depends on a node set nobody chose deliberately. Every node passed
    /// in comes back as a component, which is the invariant that makes the
    /// pass's output usable as a partition.
    ///
    /// Duplicated edges and repeated nodes are collapsed, so the same graph fed
    /// in a different shape gives the same result.
    pub fn new(nodes: &[EntityId], edges: &[(EntityId, EntityId)]) -> Self {
        let mut builder = GraphBuilder::new(nodes);
        for &(source, target) in edges {
            builder.edge(source, target);
        }
        builder.finish()
    }

    /// The projection of `matrix` restricted to `nodes`, over `channels`.
    ///
    /// Read forwards, in the stored direction, per the module docs. An edge is
    /// dropped when it falls below `floor` — a speculative relationship may be
    /// worth showing as a caveat but must not be the reason a cycle is reported,
    /// since the claim being made is that the code cannot be reordered, and a
    /// guess is not evidence for that.
    pub fn from_matrix(
        matrix: &InfluenceMatrix,
        nodes: &[EntityId],
        channels: &[Channel],
        floor: f64,
    ) -> Self {
        let mut builder = GraphBuilder::new(nodes);
        // Indexed rather than iterated: `edge` takes `&mut self`, so a `for` over
        // the node list would hold a borrow across the whole pass.
        for slot in 0..builder.ordered.len() {
            let subject = builder.ordered[slot];
            for channel in channels {
                for object in matrix.objects_on(*channel, subject) {
                    let object = EntityId::from_raw(object as u64);
                    let above = matrix
                        .detail(subject, object, *channel)
                        .is_none_or(|d| d.confidence >= floor);
                    if above {
                        builder.edge(subject, object);
                    }
                }
            }
        }
        builder.finish()
    }

    /// How many nodes are in the projection, including those with no edges.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// How many distinct edges the projection holds.
    pub fn edge_count(&self) -> usize {
        self.targets.len()
    }

    /// The nodes, ascending. This is the universe the pass reports over.
    pub fn nodes(&self) -> &[EntityId] {
        &self.nodes
    }

    /// Whether `node` is in scope for this pass.
    pub fn contains(&self, node: EntityId) -> bool {
        self.nodes.binary_search(&node).is_ok()
    }

    /// What `node` directly depends on, ascending.
    pub fn successors(&self, node: EntityId) -> impl Iterator<Item = EntityId> + '_ {
        let row = self.nodes.binary_search(&node).ok().map(|i| {
            (self.offsets[i]..self.offsets[i + 1])
                .map(move |p| self.nodes[self.targets[p] as usize])
        });
        row.into_iter().flatten()
    }

    /// The nodes carrying an edge to themselves, ascending.
    pub fn self_loops(&self) -> &BTreeSet<EntityId> {
        &self.self_loops
    }
}

/// Accumulates edges into a [`SccGraph`].
///
/// Separate from the graph so that [`SccGraph::new`] and
/// [`SccGraph::from_matrix`] cannot disagree about what an edge means — the
/// scope rule, the self-edge rule and the de-duplication are written once.
struct GraphBuilder {
    /// The caller's node set, sorted and de-duplicated. Fixed: an edge naming
    /// anything else is out of scope, not a new node.
    ordered: Vec<EntityId>,
    /// Entity id (raw) to dense slot.
    index: HashMap<u64, u32>,
    /// Dense slot to its targets, unsorted until `finish`.
    rows: Vec<Vec<u32>>,
    self_loops: BTreeSet<EntityId>,
}

impl GraphBuilder {
    fn new(nodes: &[EntityId]) -> Self {
        let mut ordered = nodes.to_vec();
        // Sorting and de-duplicating here is the whole insertion-order guarantee:
        // every vector downstream, and therefore the whole pass, is a function of
        // this one ascending sequence.
        ordered.sort_unstable();
        ordered.dedup();
        let index: HashMap<u64, u32> = ordered
            .iter()
            .enumerate()
            .map(|(i, id)| (id.raw(), i as u32))
            .collect();
        let rows = (0..ordered.len()).map(|_| Vec::new()).collect();
        GraphBuilder {
            ordered,
            index,
            rows,
            self_loops: BTreeSet::new(),
        }
    }

    fn edge(&mut self, source: EntityId, target: EntityId) {
        let (Some(&from), Some(&to)) =
            (self.index.get(&source.raw()), self.index.get(&target.raw()))
        else {
            return;
        };
        if from == to {
            self.self_loops.insert(source);
            return;
        }
        self.rows[from as usize].push(to);
    }

    fn finish(mut self) -> SccGraph {
        // Ascending and unique per row. Ascending because the walk reads a row
        // in order and a deterministic walk is the whole contract; unique
        // because a relationship recorded on three channels is one edge, and
        // counting it three times would inflate nothing useful while making the
        // edge count a function of how many channels happen to agree.
        for row in &mut self.rows {
            row.sort_unstable();
            row.dedup();
        }
        let mut offsets = Vec::with_capacity(self.rows.len() + 1);
        let mut targets = Vec::with_capacity(self.rows.iter().map(Vec::len).sum());
        offsets.push(0usize);
        for row in &self.rows {
            targets.extend_from_slice(row);
            offsets.push(targets.len());
        }
        SccGraph {
            nodes: self.ordered,
            offsets,
            targets,
            self_loops: self.self_loops,
        }
    }
}

/// Every strongly-connected component of `graph`, including singletons.
///
/// Members ascending within a component, components ascending by their lowest
/// member. Both orders are imposed after the walk rather than inherited from it,
/// so the output is a function of the graph's *content* and not of the order the
/// walk happened to take — see the module docs on determinism.
///
/// The result is a partition of [`SccGraph::nodes`]: every node is a member of
/// exactly one component, and `components().len()` is the number of nodes in no
/// cyclic relation, not the number of nodes at all.
pub fn tarjan_scc(graph: &SccGraph) -> Vec<StrongComponent> {
    let count = graph.node_count();
    let mut components: Vec<StrongComponent> = Vec::new();
    if count == 0 {
        return components;
    }

    let mut discovered = vec![UNVISITED; count];
    let mut lowlink = vec![0u32; count];
    let mut on_stack = vec![false; count];
    // Tarjan's own stack: nodes pushed on discovery and popped when their
    // component closes. Distinct from `frames`, which is the walk's position.
    let mut open: Vec<u32> = Vec::with_capacity(count);
    let mut frames: Vec<Frame> = Vec::with_capacity(count);
    let mut clock = 0u32;

    // Roots in ascending slot order, which is ascending id order. Deterministic
    // because the caller chose the ids; not "randomised to avoid an artifact of
    // id assignment" the way a paper's Louvain does, because here the id
    // assignment is deterministic and an order-dependent answer would be a
    // function of filesystem traversal.
    for root in 0..count {
        if discovered[root] != UNVISITED {
            continue;
        }
        discovered[root] = clock;
        lowlink[root] = clock;
        clock += 1;
        on_stack[root] = true;
        open.push(root as u32);
        frames.push(Frame {
            node: root as u32,
            cursor: graph.offsets[root],
        });

        while let Some(&Frame { node, cursor }) = frames.last() {
            let v = node as usize;
            if cursor < graph.offsets[v + 1] {
                let top = frames.len() - 1;
                frames[top].cursor = cursor + 1;
                let w = graph.targets[cursor] as usize;
                if discovered[w] == UNVISITED {
                    discovered[w] = clock;
                    lowlink[w] = clock;
                    clock += 1;
                    on_stack[w] = true;
                    open.push(w as u32);
                    frames.push(Frame {
                        node: w as u32,
                        cursor: graph.offsets[w],
                    });
                } else if on_stack[w] && discovered[w] < lowlink[v] {
                    // A back edge to a node still on `open`. Only those count:
                    // a node already assigned to a finished component cannot
                    // lower this one's lowlink, which is the whole reason Tarjan
                    // keeps a separate `on_stack` flag instead of testing for
                    // "already seen".
                    lowlink[v] = discovered[w];
                }
                continue;
            }

            // `v` has no neighbour left, so it is finished. It roots a component
            // exactly when nothing below it on the walk does, which is what
            // `lowlink == discovered` says.
            if lowlink[v] == discovered[v] {
                let mut members = Vec::new();
                while let Some(w) = open.pop() {
                    on_stack[w as usize] = false;
                    members.push(graph.nodes[w as usize]);
                    if w as usize == v {
                        break;
                    }
                }
                components.push(StrongComponent::of(members));
            }
            frames.pop();
            // Hand the lowlink to the frame we return into. Dropping this is the
            // classic way to get a recursive Tarjan re-implemented as an
            // iterative one *almost* right: the component partition still comes
            // out looking plausible, and only a cycle through a node that is
            // also reachable from a third branch is missed.
            if let Some(&Frame { node: parent, .. }) = frames.last() {
                let p = parent as usize;
                if lowlink[v] < lowlink[p] {
                    lowlink[p] = lowlink[v];
                }
            }
        }
    }

    components.sort_unstable_by(|a, b| a.members[0].cmp(&b.members[0]));
    components
}

/// The cycle answers, indexed for lookup by node.
///
/// This is the shape a reader wants: "is this symbol in a cycle?" and "which
/// cycle?" are asked per symbol, on a hot path, and re-running Tarjan to answer
/// either would make the question cost the repository. Everything the graph pass
/// found is here; the acyclic components are not, because a caller that has this
/// store is by construction asking about cycles.
///
/// The node index is a [`BTreeMap`] rather than a [`HashMap`], for the same
/// reason `cluster::Communities` is one: iteration order is then node order
/// for free, so determinism does not depend on every future reader remembering
/// to sort.
///
/// `SccGraph` gets no `Debug`, unlike this: it is built and dropped inside one
/// pass, and formatting a 200,000-node projection is not a debugging technique.
#[derive(Debug, Clone)]
pub struct CycleStore {
    /// Cyclic components only, ascending by lowest member.
    components: Vec<StrongComponent>,
    /// Cyclic node to its index in `components`.
    of: BTreeMap<EntityId, u32>,
    /// Nodes carrying a self-edge. Kept alongside because a self-edge is worth
    /// reporting on its own: it is the one cycle of size one, and an agent
    /// looking for a thing to break wants to know which is which.
    self_loops: BTreeSet<EntityId>,
}

impl CycleStore {
    /// Index the cyclic components of `components`, carrying `self_loops` over
    /// from the graph they were found in.
    ///
    /// A component is cyclic when it has more than one member, or when its one
    /// member carries a self-edge. A singleton with no self-edge is the ordinary
    /// case for a well-ordered graph and reporting it would make the cycle list
    /// as long as the symbol table.
    pub fn from_components(
        components: Vec<StrongComponent>,
        self_loops: BTreeSet<EntityId>,
    ) -> Self {
        let mut cyclic = Vec::new();
        let mut of = BTreeMap::new();
        for component in components {
            let self_looped = component.members[0] == *component.members.last().expect("non-empty")
                && self_loops.contains(&component.members[0]);
            if component.members.len() < 2 && !self_looped {
                continue;
            }
            let index = cyclic.len() as u32;
            for &member in &component.members {
                of.insert(member, index);
            }
            cyclic.push(component);
        }
        CycleStore {
            components: cyclic,
            of,
            self_loops,
        }
    }

    /// Find the cycles in `graph`.
    pub fn find(graph: &SccGraph) -> Self {
        CycleStore::from_components(tarjan_scc(graph), graph.self_loops().clone())
    }

    /// Project `matrix` onto `nodes` over `channels` and find its cycles.
    pub fn find_in_matrix(
        matrix: &InfluenceMatrix,
        nodes: &[EntityId],
        channels: &[Channel],
        floor: f64,
    ) -> Self {
        CycleStore::find(&SccGraph::from_matrix(matrix, nodes, channels, floor))
    }

    /// Whether there are no cycles at all.
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// How many cycles, counting a self-edge as one.
    pub fn component_count(&self) -> usize {
        self.components.len()
    }

    /// The cyclic components, ascending by their lowest member.
    pub fn components(&self) -> &[StrongComponent] {
        &self.components
    }

    /// The nodes carrying a self-edge, ascending.
    pub fn self_loops(&self) -> &BTreeSet<EntityId> {
        &self.self_loops
    }

    /// Whether `node` cannot be changed on its own.
    pub fn is_cyclic(&self, node: EntityId) -> bool {
        self.of.contains_key(&node)
    }

    /// The id of the cycle `node` is in, if any.
    pub fn cycle_of(&self, node: EntityId) -> Option<CycleId> {
        self.of
            .get(&node)
            .map(|&i| self.components[i as usize].cycle_id)
    }

    /// The whole cycle `node` is in, ascending, if it is in one.
    pub fn members_of(&self, node: EntityId) -> Option<&[EntityId]> {
        self.of
            .get(&node)
            .map(|&i| self.components[i as usize].members.as_slice())
    }

    /// Every cyclic node, in ascending id order.
    pub fn cyclic_nodes(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.of.keys().copied()
    }

    /// Approximate resident cost, for the budget tier.
    ///
    /// The same shape as [`InfluenceMatrix::approx_bytes`]: a member list and a
    /// hash slot are different kinds of cost, and one constant for both is flat
    /// at small sizes, which is the failure a budget consult cannot tolerate.
    pub fn approx_bytes(&self) -> u64 {
        let members = self
            .components
            .iter()
            .map(|c| c.members.len() as u64)
            .sum::<u64>();
        let lists = self.components.len() as u64 * 24;
        members * 8 + self.of.len() as u64 * 16 + lists + self.self_loops.len() as u64 * 16
    }
}

/// The channels in `channels` that another member of `channels` reads the other
/// way.
///
/// Passing both halves of an inverse pair into [`SccGraph::from_matrix`] does not
/// widen the question, it inverts it. [`InfluenceMatrix::add_symmetric`] writes
/// one relationship under a channel *and* under that channel's inverse, so a
/// forward read on both hands back both directions — and then every symbol on a
/// chain is mutually reachable, and the whole import graph is one component.
///
/// That is the right answer to a different question ("are these two files in the
/// same connected component?") and it is worth asking. It is just not the
/// import-cycle question, so the pair is named rather than left as a trap.
pub fn inverse_pairs(channels: &[Channel]) -> Vec<(Channel, Channel)> {
    let mut out = Vec::new();
    for (position, &channel) in channels.iter().enumerate() {
        let mirror = channel.inverse();
        // A self-inverse channel (`TypeUsers`, `Importers`, `Tests`) has no pair
        // to report, and emitting `(c, c)` would suggest there is a doubled read
        // to avoid when there is not.
        if mirror == channel {
            continue;
        }
        // Only from the earlier position, so each pair is reported once.
        if channels[position + 1..].contains(&mirror) {
            out.push((channel, mirror));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::Evidence;

    use crate::influence::FLOOR;

    /// The depth the stack claim is proved at. Recursive Tarjan needs one machine
    /// frame per level of the walk, and at debug frame sizes that is over a
    /// kilobyte: a 200,000-deep chain measures out at needing somewhere north of
    /// 256 MiB, against the 2 MiB a test thread gets. 200,000 is therefore well
    /// past the point where recursion cannot survive, so the tests distinguish
    /// the two implementations rather than merely being large. It is also the
    /// realistic shape — a monorepo's import spine is the deepest thing in the
    /// graph, not an adversarial construction.
    const DEEP: usize = 200_000;

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn ids(range: std::ops::Range<u32>) -> Vec<EntityId> {
        range.map(id).collect()
    }

    fn edges(pairs: &[(u32, u32)]) -> Vec<(EntityId, EntityId)> {
        pairs
            .iter()
            .map(|&(source, target)| (id(source), id(target)))
            .collect()
    }

    /// A resolved edge, which is what a real extractor produces.
    fn resolved() -> Evidence {
        Evidence::ResolvedSymbol {
            symbol: EntityId::PRIMARY,
        }
    }

    fn speculative() -> Evidence {
        Evidence::DynamicDispatch { candidate_count: 3 }
    }

    /// The check every one of the property tests leans on: the components
    /// returned are a partition of the nodes, and they are in the documented
    /// order.
    fn assert_is_a_partition(graph: &SccGraph, components: &[StrongComponent]) {
        let mut seen: Vec<EntityId> = components
            .iter()
            .flat_map(|c| c.members.iter().copied())
            .collect();
        let total = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), total, "a node is in more than one component");
        assert_eq!(
            total,
            graph.node_count(),
            "the components do not cover every node"
        );
        for window in components.windows(2) {
            assert!(
                window[0].members[0] < window[1].members[0],
                "components are not ordered by their lowest member: {:?} then {:?}",
                window[0].members[0],
                window[1].members[0]
            );
        }
        for component in components {
            assert_eq!(component.cycle_id, CycleId::new(component.members[0]));
            assert!(
                component.members.windows(2).all(|w| w[0] < w[1]),
                "members are not ascending: {:?}",
                component.members
            );
        }
    }

    #[test]
    fn every_node_lands_in_exactly_one_component() {
        // The load-bearing invariant: the output is a partition, so a caller can
        // use it to reason about a symbol without first checking whether it is
        // covered at all.
        let nodes = ids(0..12);
        let e = edges(&[
            (0, 1),
            (1, 2),
            (2, 0), // a three-node cycle
            (3, 4),
            (4, 3), // a two-node cycle, reached from the first by a *one-way* edge
            (0, 3), // ... which must not merge them
            (5, 6),
            (6, 5), // a two-node cycle with nothing above it
            (7, 7), // a self-loop
            (8, 9), // a plain edge
        ]);
        // 10 and 11 have no edges at all.
        let graph = SccGraph::new(&nodes, &e);
        let components = tarjan_scc(&graph);
        assert_is_a_partition(&graph, &components);
        assert_eq!(
            components.iter().filter(|c| c.members.len() > 1).count(),
            3,
            "{components:?}"
        );
        assert_eq!(components.len(), 8, "{components:?}");
        // The one-way edge is the interesting part of the fixture: two cycles
        // joined by a single direction are still two cycles, and a pass that
        // merged them would be reporting a group nothing can be done about.
        assert_eq!(components[0].members, vec![id(0), id(1), id(2)]);
        assert_eq!(components[1].members, vec![id(3), id(4)]);
    }

    #[test]
    fn a_dag_has_only_singleton_components() {
        let nodes = ids(0..6);
        let e = edges(&[(0, 1), (0, 2), (1, 3), (2, 3), (3, 4), (4, 5)]);
        let graph = SccGraph::new(&nodes, &e);
        let components = tarjan_scc(&graph);
        assert_is_a_partition(&graph, &components);
        assert!(
            components.iter().all(|c| c.members.len() == 1),
            "a DAG has no component larger than one: {components:?}"
        );
        assert!(
            CycleStore::find(&graph).is_empty(),
            "a well-ordered module reports no cycle"
        );
    }

    #[test]
    fn a_cycle_is_exactly_one_multi_node_component() {
        let nodes = ids(0..3);
        let graph = SccGraph::new(&nodes, &edges(&[(0, 1), (1, 2), (2, 0)]));
        let components = tarjan_scc(&graph);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].members, nodes);

        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1);
        assert_eq!(store.cycle_of(id(2)), Some(CycleId::new(id(0))));
        for member in &nodes {
            assert!(store.is_cyclic(*member));
            assert_eq!(store.members_of(*member), Some(&nodes[..]));
        }
    }

    #[test]
    fn two_disjoint_cycles_stay_separate() {
        // a<->b and c<->d, with a tail hanging off each and a bridge from a to
        // c that does not close. A merge here would need a path back, and the
        // direction of the bridge is the whole point.
        let nodes = ids(0..6);
        let e = edges(&[
            (0, 1),
            (1, 0),
            (2, 3),
            (3, 2),
            (0, 2), // one-way bridge
            (4, 0),
            (5, 2),
        ]);
        let graph = SccGraph::new(&nodes, &e);
        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 2, "{:?}", store.components());
        assert_eq!(store.members_of(id(0)), Some(&[id(0), id(1)][..]));
        assert_eq!(store.members_of(id(2)), Some(&[id(2), id(3)][..]));
    }

    #[test]
    fn a_node_off_every_cycle_is_not_reported_as_one() {
        // The property that decides whether the cycle list is usable at all. If
        // acyclic nodes were reported, "which symbols are stuck" would return
        // every symbol.
        let nodes = ids(0..5);
        let e = edges(&[(0, 1), (1, 0), (1, 2), (3, 4)]);
        let graph = SccGraph::new(&nodes, &e);
        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1);
        assert!(
            !store.is_cyclic(id(2)),
            "the tail depends on the cycle but is not in it"
        );
        assert_eq!(store.cycle_of(id(2)), None);
        assert_eq!(store.members_of(id(2)), None);
        assert_eq!(store.cyclic_nodes().collect::<Vec<_>>(), vec![id(0), id(1)]);
    }

    #[test]
    fn a_self_loop_is_a_cycle() {
        // A component of one member is not a cycle on its own. A self-edge is
        // the only thing that makes it one, and it cannot come from the matrix —
        // `add_edge` refuses it — so it is the case a store scan has to handle.
        let nodes = ids(0..3);
        let e = edges(&[(0, 0), (0, 1), (1, 2)]);
        let graph = SccGraph::new(&nodes, &e);
        assert_eq!(graph.self_loops().len(), 1);

        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1);
        assert!(store.is_cyclic(id(0)));
        assert_eq!(store.members_of(id(0)), Some(&[id(0)][..]));
        assert_eq!(store.cycle_of(id(0)), Some(CycleId::new(id(0))));
        assert!(!store.is_cyclic(id(1)), "a plain edge is not a cycle");
    }

    #[test]
    fn components_are_ordered_by_their_lowest_member() {
        // The id in the name is the id the order is by, so a cycle can be looked
        // up by position as well as by lookup.
        let nodes = ids(0..9);
        // Seeded out of order, and the edges run backwards relative to the ids,
        // so neither the input order nor the walk order is already sorted. Every
        // non-trivial group is a real cycle; `0 -> 1` reaches into one of them
        // and must not merge it with `0`.
        let e = edges(&[(7, 8), (8, 7), (4, 5), (5, 4), (1, 2), (2, 1), (0, 1)]);
        let graph = SccGraph::new(&nodes, &e);
        let components = tarjan_scc(&graph);
        assert_is_a_partition(&graph, &components);
        let anchors: Vec<EntityId> = components.iter().map(|c| c.members[0]).collect();
        assert_eq!(anchors, vec![id(0), id(1), id(3), id(4), id(6), id(7)]);
    }

    #[test]
    fn the_result_does_not_depend_on_the_order_nodes_are_supplied_in() {
        let mut nodes = ids(0..20);
        let mut e = Vec::new();
        for i in 0..20u32 {
            e.push((id(i), id((i + 1) % 20)));
        }
        let forwards = tarjan_scc(&SccGraph::new(&nodes, &e));
        nodes.reverse();
        let backwards = tarjan_scc(&SccGraph::new(&nodes, &e));
        assert_eq!(forwards, backwards);
    }

    #[test]
    fn the_result_does_not_depend_on_the_order_edges_are_supplied_in() {
        // Two cycles joined by a one-way bridge, plus a tail, so a walk that
        // happened to be order-sensitive would close or split something.
        let nodes = ids(0..8);
        let e = edges(&[
            (0, 1),
            (1, 2),
            (2, 0),
            (3, 4),
            (4, 3),
            (0, 3),
            (2, 5),
            (6, 7),
        ]);
        let forwards = tarjan_scc(&SccGraph::new(&nodes, &e));

        let mut reversed = e.clone();
        reversed.reverse();
        assert_eq!(forwards, tarjan_scc(&SccGraph::new(&nodes, &reversed)));

        // An interleaving, which is a different permutation from the reversal and
        // not the identity. Evens then odds, rather than a stride by a coprime
        // step: a stride only terminates when the step and the length are
        // coprime, which is a property of a fixture that is one edited edge away
        // from hanging the test run.
        let mut strided: Vec<(EntityId, EntityId)> =
            (0..e.len()).step_by(2).map(|i| e[i]).collect();
        strided.extend((1..e.len()).step_by(2).map(|i| e[i]));
        assert_eq!(strided.len(), e.len());
        assert_eq!(forwards, tarjan_scc(&SccGraph::new(&nodes, &strided)));
    }

    #[test]
    fn the_same_graph_produces_the_same_cycles_twice() {
        // Determinism as an equality rather than as an inspection, because a
        // reader that saw a different order on the second run would be looking at
        // the same cycles and could not tell.
        let nodes = ids(0..10);
        let e = edges(&[
            (4, 5),
            (5, 6),
            (6, 4),
            (1, 2),
            (2, 1),
            (0, 1),
            (7, 7),
            (8, 9),
        ]);
        let graph = SccGraph::new(&nodes, &e);
        let first = CycleStore::find(&graph);
        let second = CycleStore::find(&graph);
        assert_eq!(first.components(), second.components());
        assert_eq!(
            first.cyclic_nodes().collect::<Vec<_>>(),
            second.cyclic_nodes().collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_two_hundred_thousand_deep_chain_does_not_overflow_the_stack() {
        // A spine of 200,000 imports. The depth-first walk is 200,000 frames
        // deep, which is what a recursive Tarjan would need on the machine stack;
        // the explicit frame vector is heap, so the depth is a length and not a
        // hazard. It is also the realistic shape: a monorepo's import spine is
        // the deepest thing in the graph, not an adversarial construction.
        let nodes = ids(0..DEEP as u32);
        let e: Vec<(EntityId, EntityId)> = (1..DEEP as u32).map(|i| (id(i - 1), id(i))).collect();
        let graph = SccGraph::new(&nodes, &e);
        assert_eq!(graph.node_count(), DEEP);
        assert_eq!(graph.edge_count(), DEEP - 1);

        let components = tarjan_scc(&graph);
        assert_eq!(components.len(), DEEP, "a chain has no merged pair");
        assert!(components.iter().all(|c| c.members.len() == 1));
        assert!(
            CycleStore::find(&graph).is_empty(),
            "and nothing in it is a cycle"
        );
    }

    #[test]
    fn a_two_hundred_thousand_deep_ring_is_one_component() {
        // The same depth with the last edge closed, so the pass has to drain a
        // 200,000-entry `open` stack and the *component* is the deep one rather
        // than the walk. The two tests together cover both places the depth
        // accumulates.
        let nodes = ids(0..DEEP as u32);
        let mut e: Vec<(EntityId, EntityId)> =
            (1..DEEP as u32).map(|i| (id(i - 1), id(i))).collect();
        e.push((id(DEEP as u32 - 1), id(0)));

        let components = tarjan_scc(&SccGraph::new(&nodes, &e));
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].members.len(), DEEP);
        assert_eq!(components[0].members, nodes);
    }

    #[test]
    fn the_pass_holds_no_frame_per_level_so_a_tiny_stack_suffices() {
        // The sharper form of the stack claim, and the one worth having: 256 KiB
        // of machine stack is a few hundred frames at debug frame sizes, and the
        // measured requirement for a *recursive* Tarjan on this chain is over
        // 256 MiB. So a run that finishes here is not "lucky with the default
        // test thread's 2 MiB" — it is proof that the walk's depth is a vector
        // length and not a call depth.
        let handle = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| {
                let nodes = ids(0..DEEP as u32);
                let e: Vec<(EntityId, EntityId)> =
                    (1..DEEP as u32).map(|i| (id(i - 1), id(i))).collect();
                tarjan_scc(&SccGraph::new(&nodes, &e)).len()
            })
            .expect("spawn");
        assert_eq!(handle.join().expect("the pass must not overflow"), DEEP);
    }

    #[test]
    fn duplicate_edges_do_not_change_the_result() {
        let nodes = ids(0..4);
        let once = edges(&[(0, 1), (1, 2), (2, 0)]);
        let mut thrice = once.clone();
        thrice.extend_from_slice(&once);
        thrice.extend_from_slice(&once);
        let graph = SccGraph::new(&nodes, &thrice);
        assert_eq!(graph.edge_count(), 3, "one relationship is one edge");
        assert_eq!(
            tarjan_scc(&graph),
            tarjan_scc(&SccGraph::new(&nodes, &once))
        );
    }

    #[test]
    fn a_reverse_edge_is_what_turns_a_chain_into_a_cycle() {
        // Direction is the whole question. One edge decides whether the answer
        // is three components or one, which is why the projection reads the
        // stored direction and never a symmetrised view.
        let nodes = ids(0..3);
        let forward = SccGraph::new(&nodes, &edges(&[(0, 1), (1, 2)]));
        assert_eq!(tarjan_scc(&forward).len(), 3);

        let closed = SccGraph::new(&nodes, &edges(&[(0, 1), (1, 2), (2, 0)]));
        assert_eq!(tarjan_scc(&closed).len(), 1);
    }

    #[test]
    fn an_edge_leaving_the_node_set_does_not_close_a_cycle() {
        // A cycle through a symbol the caller left out of scope is a claim about
        // a subgraph nobody asked about. Dropping the edge also drops the claim,
        // and the node set still comes back whole.
        let nodes = vec![id(0), id(1)];
        let e = edges(&[(0, 1), (1, 0), (1, 2), (2, 0)]);
        let graph = SccGraph::new(&nodes, &e);
        assert_eq!(graph.node_count(), 2, "2 is not in scope");
        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1);
        assert_eq!(store.members_of(id(0)), Some(&[id(0), id(1)][..]));
        assert!(!store.is_cyclic(id(2)));
    }

    #[test]
    fn a_node_with_no_edges_is_its_own_component() {
        // Dropping isolated nodes would break the partition invariant that every
        // caller of this module relies on.
        let nodes = ids(0..4);
        let graph = SccGraph::new(&nodes, &edges(&[(0, 1)]));
        let components = tarjan_scc(&graph);
        assert_is_a_partition(&graph, &components);
        assert_eq!(components.len(), 4);
        assert!(components.iter().all(|c| c.members == vec![c.members[0]]));
    }

    #[test]
    fn a_node_outside_the_bitmap_key_space_is_still_a_component() {
        // Its id cannot be stored in a `RoaringBitmap`, so a design that kept the
        // self-edge set in one would lose exactly the nodes with the widest ids.
        let wide = EntityId::new(4, 7);
        assert_eq!(wide.to_bits(), None);
        let graph = SccGraph::new(&[wide, id(1)], &[(wide, wide)]);
        let store = CycleStore::find(&graph);
        assert!(store.is_cyclic(wide));
        assert_eq!(store.members_of(wide), Some(&[wide][..]));
        assert_eq!(store.self_loops().len(), 1);
    }

    #[test]
    fn a_nested_cycle_merges_with_the_cycle_around_it() {
        // b<->d inside a<->b<->c. The inner pair is a cycle on its own and a
        // subset of the outer one, and the answer is the outer one — which is
        // the distinction between a strongly-connected component and "a cycle
        // someone happened to find".
        let nodes = ids(0..4);
        let e = edges(&[(0, 1), (1, 2), (2, 0), (1, 3), (3, 1)]);
        let graph = SccGraph::new(&nodes, &e);
        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1, "{:?}", store.components());
        assert_eq!(store.members_of(id(3)), Some(&nodes[..]));
    }

    #[test]
    fn an_empty_graph_has_no_components() {
        let graph = SccGraph::new(&[], &[]);
        assert_eq!(graph.node_count(), 0);
        assert!(tarjan_scc(&graph).is_empty());
        assert!(CycleStore::find(&graph).is_empty());
        assert_eq!(CycleStore::find(&graph).cycle_of(id(0)), None);
    }

    #[test]
    fn a_cycle_id_anchors_on_its_lowest_member_and_names_nothing_empty() {
        assert_eq!(
            CycleId::of(&[id(9), id(4), id(7)]),
            Some(CycleId::new(id(4)))
        );
        assert_eq!(CycleId::of(&[]), None, "an empty component has no anchor");
        assert_eq!(CycleId::new(id(4)).anchor(), id(4));
        assert_eq!(CycleId::new(id(4)).to_string(), "scc:4");
    }

    #[test]
    fn a_two_node_cycle_is_one_component_and_not_two() {
        let nodes = vec![id(1), id(2)];
        let graph = SccGraph::new(&nodes, &edges(&[(1, 2), (2, 1), (1, 2)]));
        let store = CycleStore::find(&graph);
        assert_eq!(store.component_count(), 1);
        assert_eq!(store.cycle_of(id(1)), store.cycle_of(id(2)));
        assert_eq!(store.cyclic_nodes().count(), 2);
    }

    #[test]
    fn the_store_reports_only_what_a_cyclic_reader_asked_for() {
        let nodes = ids(0..6);
        let e = edges(&[(0, 1), (1, 2), (2, 0), (3, 4)]);
        let graph = SccGraph::new(&nodes, &e);
        let store = CycleStore::find(&graph);
        assert!(!store.is_empty());
        assert_eq!(store.component_count(), 1);
        // The acyclic component is dropped, so the store is not the SCC result
        // wearing a different name.
        assert_eq!(store.components().len(), 1);
        assert_eq!(store.members_of(id(0)), Some(&[id(0), id(1), id(2)][..]));
        assert!(graph.successors(id(0)).eq([id(1)].into_iter()));
        assert!(graph.successors(id(4)).next().is_none());
        assert!(graph.contains(id(5)) && !graph.contains(id(6)));
    }

    #[test]
    fn resident_cost_grows_with_the_data() {
        // Approximate, but monotonic — the budget consults it.
        let empty = CycleStore::find(&SccGraph::new(&[], &[]));
        let one = CycleStore::find(&SccGraph::new(&[id(0), id(1)], &edges(&[(0, 1), (1, 0)])));
        let three = CycleStore::find(&SccGraph::new(
            &ids(0..4),
            &edges(&[(0, 1), (1, 2), (2, 0)]),
        ));
        assert!(one.approx_bytes() > empty.approx_bytes());
        assert!(three.approx_bytes() > one.approx_bytes());
    }

    #[test]
    fn reading_a_matrix_forwards_keeps_a_chain_a_chain() {
        // `add_symmetric` writes a call under `Callees` as caller -> callee and
        // under `Callers` as callee -> caller. Reading `Callees` forwards is
        // therefore already the dependency direction, and a call chain comes
        // back as three components rather than one.
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m.add_symmetric(id(2), id(3), Channel::Callees, 1.0, resolved())
            .expect("edge");

        let graph = SccGraph::from_matrix(&m, &ids(1..4), &[Channel::Callees], FLOOR);
        assert_eq!(graph.edge_count(), 2);
        assert_eq!(tarjan_scc(&graph).len(), 3);
        assert!(CycleStore::find(&graph).is_empty());
    }

    #[test]
    fn reading_a_matrix_finds_a_cycle_on_one_channel() {
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Dependencies, 1.0, resolved())
            .expect("edge");
        m.add_edge(id(2), id(3), Channel::Dependencies, 1.0, resolved())
            .expect("edge");
        m.add_edge(id(3), id(1), Channel::Dependencies, 1.0, resolved())
            .expect("edge");
        // A one-way edge leaving the cycle, so the tail is exercised too.
        m.add_edge(id(1), id(4), Channel::Dependencies, 1.0, resolved())
            .expect("edge");

        let nodes = ids(1..6);
        let store = CycleStore::find_in_matrix(&m, &nodes, &[Channel::Dependencies], FLOOR);
        assert_eq!(store.component_count(), 1, "{:?}", store.components());
        assert_eq!(store.members_of(id(2)), Some(&[id(1), id(2), id(3)][..]));
        assert!(
            !store.is_cyclic(id(4)),
            "a dependent is not stuck in the cycle"
        );
        assert!(
            !store.is_cyclic(id(5)),
            "and an unrelated symbol is not either"
        );
    }

    #[test]
    fn a_sub_floor_edge_does_not_close_a_cycle() {
        // A speculative relationship is worth surfacing as a caveat and is not
        // evidence that the code cannot be reordered. A cycle claimed on the
        // strength of one is an agent restructuring correct code.
        let mut m = InfluenceMatrix::new();
        m.add_edge(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m.add_edge(
            id(2),
            id(3),
            Channel::Callees,
            speculative().base_confidence(),
            speculative(),
        )
        .expect("edge");
        m.add_edge(id(3), id(1), Channel::Callees, 1.0, resolved())
            .expect("edge");
        let nodes = ids(1..4);

        assert_eq!(
            CycleStore::find_in_matrix(&m, &nodes, &[Channel::Callees], FLOOR).component_count(),
            0,
            "the cycle is held by one speculative edge"
        );
        // The edge is still there, so a caller can present it as a caveat — the
        // filter is on the claim, not on the data.
        assert_eq!(m.edge_count(), 3);
        // And a floor of zero sees the whole graph.
        assert_eq!(
            CycleStore::find_in_matrix(&m, &nodes, &[Channel::Callees], 0.0).component_count(),
            1
        );
    }

    #[test]
    fn reading_an_inverse_pair_reads_both_directions() {
        // The footgun, as a test. The store writes a relationship twice, under a
        // channel and its inverse, so asking for both channels in one pass hands
        // back both directions of every call — and the entire chain becomes one
        // component. Correct for the connected-components question, useless for
        // the cycle question, and invisible without this.
        let mut m = InfluenceMatrix::new();
        m.add_symmetric(id(1), id(2), Channel::Callees, 1.0, resolved())
            .expect("edge");
        m.add_symmetric(id(2), id(3), Channel::Callees, 1.0, resolved())
            .expect("edge");
        let nodes = ids(1..4);

        let forwards = SccGraph::from_matrix(&m, &nodes, &[Channel::Callees], FLOOR);
        assert_eq!(forwards.edge_count(), 2);

        let both = SccGraph::from_matrix(&m, &nodes, &[Channel::Callers, Channel::Callees], FLOOR);
        assert_eq!(both.edge_count(), 4, "each relationship, both ways");
        assert_eq!(
            tarjan_scc(&both).len(),
            1,
            "which is a different question, not a better answer"
        );
    }

    #[test]
    fn inverse_pairs_names_the_channels_that_symmetrise() {
        assert_eq!(
            inverse_pairs(&[Channel::Callers, Channel::Callees]),
            vec![(Channel::Callers, Channel::Callees)]
        );
        // Each pair is reported once, ordered by position: supplied one way round
        // it comes back the other, and a caller that sorts the result first will
        // get the same set from both.
        assert_eq!(
            inverse_pairs(&[Channel::Callees, Channel::Callers]),
            vec![(Channel::Callees, Channel::Callers)]
        );
        assert!(inverse_pairs(&[Channel::Callees]).is_empty());
        assert!(inverse_pairs(&[]).is_empty());
        // A self-inverse channel has no pair to report: reading it twice finds
        // the same edges, not the opposite ones.
        assert!(inverse_pairs(&[Channel::TypeUsers, Channel::TypeUsers]).is_empty());
        assert_eq!(
            inverse_pairs(&[Channel::Importers, Channel::Callees, Channel::Callers]),
            vec![(Channel::Callees, Channel::Callers)]
        );
        // Three channels with no inverse among them: nothing is doubled.
        assert!(inverse_pairs(&[Channel::Callees, Channel::Tests, Channel::TypeUsers]).is_empty());
    }
}
