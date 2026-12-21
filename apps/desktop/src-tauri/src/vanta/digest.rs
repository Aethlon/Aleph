//! The project knowledge digest: the "subsystems + key entities" block that
//! makes a one-shot build possible without re-exploration.
//!
//! The text is the one the old `memory/graph/digest.rs` produced, byte for byte,
//! because it is injected into every system prompt and a prompt change is not
//! something to smuggle in under an engine migration. Only the *source* of each
//! number changed:
//!
//! | Digest field | Before | Now |
//! |---|---|---|
//! | `node_count` / `edge_count` | rows in `graph_nodes` / `graph_edges` | [`vanta::graph::Snapshot`] |
//! | communities | `graph_communities` from a Louvain port that discarded the expected-degree term | [`vanta_index::cluster::louvain`] over the influence matrix |
//! | community label | first non-null `community_name` | [`vanta_index::cluster::label_communities`] |
//! | `top_nodes` | member labels by degree | [`vanta_index::analysis::god_nodes_per_community`] |
//! | `god_nodes` | top ten by degree over stored edges | [`vanta_index::analysis::god_nodes`] |
//!
//! Degrees come from the influence matrix rather than from an edge count, which
//! is the substantive difference: the old code summed the two halves of every
//! relationship, so one call recorded once was counted twice and two
//! unidirectional edges between one pair of symbols scored higher than one
//! bidirectional one. `GodNode::degree` is the *union* of the halves for exactly
//! this reason.

use serde::{Deserialize, Serialize};
use vanta_core::{Channel, EntityId};
use vanta_index::analysis;

use super::graph::Snapshot;
use super::service::VantaService;

/// One subsystem as the digest describes it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommunityDigest {
    pub id: String,
    pub label: String,
    pub member_count: usize,
    pub top_nodes: Vec<String>,
}

/// The whole digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphDigest {
    pub node_count: usize,
    pub edge_count: usize,
    pub communities: Vec<CommunityDigest>,
    pub god_nodes: Vec<String>,
}

/// How many members of one community the digest names.
const TOP_NODES_PER_COMMUNITY: usize = 5;
/// How many communities the rendered text lists.
const RENDERED_COMMUNITIES: usize = 8;
/// How many god nodes the rendered text names.
const GOD_NODES: usize = analysis::DEFAULT_GOD_NODE_LIMIT;

/// Build the digest from a resolved snapshot.
///
/// `service` is taken for the influence matrix alone — the clustering and the
/// ranking are whole-graph computations over it, and re-deriving either from the
/// snapshot's adjacency would be a second, disagreeing implementation of the same
/// question.
pub fn digest_from_snapshot(service: &VantaService, snapshot: &Snapshot) -> GraphDigest {
    let matrix = service.index().influence();
    let entities = snapshot.entities().to_vec();

    // Key entities per community, ranked exactly as the graph-wide ranking
    // ranks so a community's five can be compared against the ten below. The
    // partition is the snapshot's own, so a community named in the payload and a
    // community ranked here are the same set of symbols.
    let per_community = analysis::god_nodes_per_community(
        matrix,
        snapshot.community_map(),
        &Channel::ALL,
        0.0,
        TOP_NODES_PER_COMMUNITY,
    );

    let communities: Vec<CommunityDigest> = snapshot
        .communities()
        .iter()
        .map(|row| {
            let top_nodes: Vec<String> = row
                .key
                .and_then(|key| per_community.get(&key))
                .map(|entries| {
                    entries
                        .iter()
                        .map(|node| snapshot.label_of(node.id).to_string())
                        .collect()
                })
                .or_else(|| {
                    // No relationships at all: the community is a singleton, and
                    // naming it by its own member is more use to a reader than
                    // naming nothing.
                    if row.members.is_empty() {
                        None
                    } else {
                        Some(
                            row.members
                                .iter()
                                .take(TOP_NODES_PER_COMMUNITY)
                                .map(|m| snapshot.label_of_index(*m).to_string())
                                .collect(),
                        )
                    }
                })
                .unwrap_or_default();
            CommunityDigest {
                id: row.id.clone(),
                label: row.name.clone(),
                member_count: row.member_count,
                top_nodes,
            }
        })
        .collect();

    let god_nodes: Vec<String> =
        analysis::god_nodes(matrix, &entities, &Channel::ALL, 0.0, GOD_NODES)
            .iter()
            .map(|node| snapshot.label_of(node.id).to_string())
            .collect();

    GraphDigest {
        node_count: snapshot.node_count(),
        edge_count: snapshot.edge_count(),
        communities,
        god_nodes,
    }
}

/// Render the digest as prompt text.
///
/// The format is fixed by the prompts that already embed it: one line of size,
/// an optional `Subsystems:` block, an optional `Key entities:` line. An empty
/// digest still renders its size line, because an agent that can see "0 nodes,
/// 0 edges" knows the graph is empty rather than unindexed.
pub fn render_digest_text(digest: &GraphDigest) -> String {
    let mut parts = Vec::new();
    parts.push(format!(
        "Knowledge graph: {} nodes, {} edges.",
        digest.node_count, digest.edge_count
    ));
    if !digest.communities.is_empty() {
        let subs: Vec<String> = digest
            .communities
            .iter()
            .take(RENDERED_COMMUNITIES)
            .map(|c| {
                format!(
                    "{} ({} nodes): {}",
                    c.label,
                    c.member_count,
                    c.top_nodes.join(", ")
                )
            })
            .collect();
        parts.push(format!("Subsystems:\n{}", subs.join("\n")));
    }
    if !digest.god_nodes.is_empty() {
        parts.push(format!("Key entities: {}", digest.god_nodes.join(", ")));
    }
    parts.join("\n")
}

/// Build and render in one step, for the prompt paths.
pub fn digest_text(service: &VantaService) -> Result<String, String> {
    let snapshot = super::graph::snapshot_for(service)?;
    let digest = digest_from_snapshot(service, &snapshot);
    Ok(render_digest_text(&digest))
}

/// Whether an entity is one the snapshot holds, for callers resolving an id.
pub fn knows(snapshot: &Snapshot, entity: EntityId) -> bool {
    snapshot.entities().contains(&entity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanta::graph::Snapshot;

    // -- Rendering ---------------------------------------------------------

    fn sample() -> GraphDigest {
        GraphDigest {
            node_count: 6,
            edge_count: 7,
            communities: vec![CommunityDigest {
                id: "c0".to_string(),
                label: "auth".to_string(),
                member_count: 3,
                top_nodes: vec!["login".to_string(), "session".to_string()],
            }],
            god_nodes: vec!["login".to_string(), "db".to_string()],
        }
    }

    #[test]
    fn render_digest_text_lists_subsystems_and_key_entities() {
        // The exact assertions the old module made: this text is in every system
        // prompt, so its shape is a contract rather than a formatting choice.
        let text = render_digest_text(&sample());
        assert!(text.contains("Knowledge graph: 6 nodes, 7 edges."));
        assert!(text.contains("auth (3 nodes): login, session"));
        assert!(text.contains("Key entities: login, db"));
    }

    #[test]
    fn render_digest_text_empty_digest_has_no_optional_sections() {
        let digest = GraphDigest {
            node_count: 0,
            edge_count: 0,
            communities: vec![],
            god_nodes: vec![],
        };
        let text = render_digest_text(&digest);
        assert!(text.contains("Knowledge graph: 0 nodes, 0 edges."));
        assert!(!text.contains("Subsystems"));
        assert!(!text.contains("Key entities"));
    }

    #[test]
    fn render_digest_text_lists_at_most_eight_subsystems() {
        let digest = GraphDigest {
            node_count: 100,
            edge_count: 100,
            communities: (0..20)
                .map(|i| CommunityDigest {
                    id: format!("c{i}"),
                    label: format!("sub{i}"),
                    member_count: i + 1,
                    top_nodes: vec![format!("f{i}")],
                })
                .collect(),
            god_nodes: vec!["hub".to_string()],
        };
        let text = render_digest_text(&digest);
        assert!(text.contains("sub7 (8 nodes)"));
        assert!(!text.contains("sub8 (9 nodes)"));
        assert!(text.contains("Key entities: hub"));
    }

    #[test]
    fn render_digest_text_does_not_reorder_communities() {
        // The digest arrives largest-first and must be rendered in that order;
        // re-sorting by label here would make the block shuffle between runs.
        let mut digest = sample();
        digest.communities.insert(
            0,
            CommunityDigest {
                id: "c1".to_string(),
                label: "zeta".to_string(),
                member_count: 9,
                top_nodes: vec!["z".to_string()],
            },
        );
        let text = render_digest_text(&digest);
        let zeta = text.find("zeta").expect("zeta listed");
        let auth = text.find("auth").expect("auth listed");
        assert!(zeta < auth, "the caller's order must survive rendering");
    }

    // -- Derivation --------------------------------------------------------

    fn service_with(files: &[(&str, &str)]) -> VantaService {
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = files
            .iter()
            .map(|(path, content)| (path.to_string(), content.to_string()))
            .collect();
        service.index_sources(&items).expect("the fixtures parse");
        service
    }

    #[test]
    fn an_empty_index_renders_a_zero_sized_digest_and_no_sections() {
        let service = VantaService::in_memory().expect("an in-memory service");
        let snapshot = Snapshot::for_test(&service);
        let digest = digest_from_snapshot(&service, &snapshot);
        assert_eq!(digest.node_count, 0);
        assert_eq!(digest.edge_count, 0);
        assert!(digest.communities.is_empty());
        assert!(digest.god_nodes.is_empty());
        let text = render_digest_text(&digest);
        assert_eq!(text, "Knowledge graph: 0 nodes, 0 edges.");
    }

    #[test]
    fn a_connected_project_reports_nodes_edges_and_a_ranked_god_node() {
        let service = service_with(&[
            (
                "src/auth.rs",
                "pub struct Session;\npub fn login() -> Session { Session }\npub fn logout() {}\n",
            ),
            ("src/db.rs", "pub fn connect() -> u32 { 1 }\n"),
        ]);
        let snapshot = Snapshot::for_test(&service);
        let digest = digest_from_snapshot(&service, &snapshot);

        assert!(digest.node_count >= 4, "{digest:?}");
        assert!(
            !digest.communities.is_empty(),
            "louvain must label the graph"
        );
        assert!(
            digest.god_nodes.len() <= GOD_NODES,
            "god nodes are capped: {digest:?}"
        );
        for community in &digest.communities {
            assert!(
                community.top_nodes.len() <= TOP_NODES_PER_COMMUNITY,
                "{community:?}"
            );
            assert!(
                community.id.starts_with('c'),
                "a community id is Louvain's ordinal: {community:?}"
            );
        }
        // Communities arrive largest-first so the rendered block is stable.
        let counts: Vec<usize> = digest.communities.iter().map(|c| c.member_count).collect();
        let mut descending = counts.clone();
        descending.sort_by(|a, b| b.cmp(a));
        assert_eq!(counts, descending);
    }

    #[test]
    fn two_runs_over_one_tree_produce_the_same_digest() {
        let files = [
            (
                "src/auth.rs",
                "pub struct Session;\npub fn login() -> Session { Session }\n",
            ),
            (
                "src/db.rs",
                "pub fn connect() -> u32 { 1 }\npub fn close() {}\n",
            ),
        ];
        let first = {
            let service = service_with(&files);
            let snapshot = Snapshot::for_test(&service);
            digest_from_snapshot(&service, &snapshot)
        };
        let second = {
            let service = service_with(&files);
            let snapshot = Snapshot::for_test(&service);
            digest_from_snapshot(&service, &snapshot)
        };
        assert_eq!(
            serde_json::to_string(&first).ok(),
            serde_json::to_string(&second).ok(),
            "a digest that reorders between runs is not an answer"
        );
    }

    #[test]
    fn the_digest_uses_the_snapshot_partition_rather_than_a_second_clustering() {
        // The digest's communities and the payload's `metadata.community` are the
        // same partition, which is why the map lives on the snapshot rather than
        // being recomputed here.
        let service = service_with(&[("src/a.rs", "pub fn a() {}\npub fn b() {}\n")]);
        let snapshot = Snapshot::for_test(&service);
        let assignment = snapshot.community_map();
        assert_eq!(assignment.len(), snapshot.node_count());
        for id in snapshot.entities() {
            assert!(assignment.contains_key(id), "{id} has no community");
        }
        for row in snapshot.communities() {
            assert!(row.key.is_some(), "a row without a key cannot be ranked");
            let members: usize = snapshot
                .entities()
                .iter()
                .filter(|e| assignment.get(*e) == row.key.as_ref())
                .count();
            assert_eq!(
                members, row.member_count,
                "{} disagrees with the map",
                row.id
            );
        }
    }

    #[test]
    fn a_community_label_is_the_ordinal_the_ranker_keys_on() {
        // `CommunityId` has no public constructor from an integer — the engine
        // mints them — so the label in the payload is the only handle a caller
        // has. These assertions pin its spelling, which both the payload's
        // `metadata.community` and the digest's `id` are written against.
        let service = service_with(&[
            ("src/a.rs", "pub fn a() {}\npub fn b() {}\n"),
            ("src/b.rs", "pub fn c() {}\n"),
        ]);
        let snapshot = Snapshot::for_test(&service);
        for row in snapshot.communities() {
            assert!(
                row.id.starts_with('c') && row.id.len() > 1,
                "a community label is `c<N>`: {}",
                row.id
            );
            assert!(
                row.id[1..].chars().all(|c| c.is_ascii_digit()),
                "{}",
                row.id
            );
            assert_eq!(
                row.key.map(|k| k.to_string()),
                Some(row.id.clone()),
                "the label and the key must be the same thing written twice"
            );
        }
    }

    #[test]
    fn the_channel_set_is_every_channel_so_the_digest_sees_every_relationship() {
        // A digest that omitted a channel would report a repository with fewer
        // relationships than it has, with nothing to say which were dropped.
        assert_eq!(Channel::ALL.len(), 7);
        assert!(Channel::ALL.contains(&Channel::Callees));
        assert!(Channel::ALL.contains(&Channel::Importers));
        assert!(Channel::ALL.contains(&Channel::TypeUsers));
    }

    #[test]
    fn a_label_is_looked_up_by_the_entity_the_ranker_hands_back() {
        // The ranking module deals in ids and never in names, so the digest has to
        // translate; a missing id would silently drop a key entity.
        let service = service_with(&[("src/a.rs", "pub fn alpha() {}\n")]);
        let snapshot = Snapshot::for_test(&service);
        let entities = snapshot.entities();
        assert!(!entities.is_empty());
        for entity in entities {
            assert!(!snapshot.label_of(*entity).is_empty());
            assert!(knows(&snapshot, *entity));
        }
    }
}
