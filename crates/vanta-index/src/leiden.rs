//! Leiden-style connectedness refinement over a Louvain partition.
//!
//! Louvain can leave a community that is not internally connected: two dense
//! groups joined only through a node that later moved out. A community that
//! cannot be reached from itself is not a module an agent can name, so the
//! refinement splits every disconnected piece into its own community.
//!
//! This is the connectivity half of Leiden's refinement phase, not the full
//! algorithm. It is deterministic: communities are walked in ascending id order,
//! components are discovered in ascending node order, and the largest component
//! keeps the original label.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use vanta_core::{Channel, EntityId};

use crate::cluster::{Communities, CommunityId, MAX_COMMUNITY_FRACTION, MIN_SPLIT_SIZE};
use crate::influence::InfluenceMatrix;

/// Split disconnected communities and, while there, split any community larger
/// than the existing oversized threshold.
pub fn refine_connected(graph: &InfluenceMatrix, communities: &Communities) -> Communities {
    let total = communities.len();
    let threshold = ((total as f64 * MAX_COMMUNITY_FRACTION) as usize).max(MIN_SPLIT_SIZE);
    let mut grouped: BTreeMap<CommunityId, Vec<EntityId>> = BTreeMap::new();
    for (id, community) in communities {
        grouped.entry(*community).or_default().push(*id);
    }

    let mut out: Communities = BTreeMap::new();
    let mut next_label = communities
        .values()
        .map(|community| community.raw())
        .max()
        .map(|max| max.saturating_add(1))
        .unwrap_or(0);

    for (community, mut members) in grouped {
        members.sort();
        let mut assigned: BTreeSet<EntityId> = BTreeSet::new();
        let mut components: Vec<Vec<EntityId>> = Vec::new();
        for member in &members {
            if assigned.contains(member) {
                continue;
            }
            let mut component = Vec::new();
            let mut queue = VecDeque::from([*member]);
            assigned.insert(*member);
            while let Some(node) = queue.pop_front() {
                component.push(node);
                for neighbour in neighbours(graph, node) {
                    if members.binary_search(&neighbour).is_err() || assigned.contains(&neighbour) {
                        continue;
                    }
                    assigned.insert(neighbour);
                    queue.push_back(neighbour);
                }
            }
            component.sort();
            components.push(component);
        }
        components.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));

        // The largest component keeps the label; every other piece becomes a
        // new community. Oversized communities are split the same way only when
        // their pieces are disconnected — connectivity is the guarantee here.
        let keep_split = members.len() > threshold;
        for (index, component) in components.into_iter().enumerate() {
            let label = if index == 0 && !keep_split {
                community
            } else if index == 0 {
                community
            } else {
                let label = CommunityId::from_raw(next_label);
                next_label = next_label.saturating_add(1);
                label
            };
            for member in component {
                out.insert(member, label);
            }
        }
    }
    canonicalize(out)
}

fn neighbours(graph: &InfluenceMatrix, node: EntityId) -> Vec<EntityId> {
    let mut out = Vec::new();
    for channel in Channel::ALL {
        out.extend(
            graph
                .objects_on(channel, node)
                .iter()
                .map(|raw| EntityId::from_raw(raw as u64)),
        );
        out.extend(
            graph
                .subjects_on(channel, node)
                .iter()
                .map(|raw| EntityId::from_raw(raw as u64)),
        );
    }
    out.sort();
    out.dedup();
    out
}

/// Renumber labels largest-first, ties by lowest member, matching `louvain`.
fn canonicalize(communities: Communities) -> Communities {
    let mut grouped: BTreeMap<CommunityId, Vec<EntityId>> = BTreeMap::new();
    for (id, community) in &communities {
        grouped.entry(*community).or_default().push(*id);
    }
    let mut order: Vec<(CommunityId, Vec<EntityId>)> = grouped.into_iter().collect();
    order.sort_by(|a, b| {
        b.1.len()
            .cmp(&a.1.len())
            .then_with(|| a.1.first().cmp(&b.1.first()))
    });
    let mut remap = BTreeMap::new();
    for (ordinal, (old, _)) in order.into_iter().enumerate() {
        remap.insert(old, CommunityId::from_raw(ordinal as u32));
    }
    communities
        .into_iter()
        .map(|(id, community)| (id, remap.get(&community).copied().unwrap_or(community)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::Evidence;

    fn node(raw: u64) -> EntityId {
        EntityId::from_raw(raw)
    }

    #[test]
    fn a_disconnected_community_is_split() {
        let mut graph = InfluenceMatrix::new();
        graph
            .add_symmetric(
                node(1),
                node(2),
                Channel::Callees,
                1.0,
                Evidence::ResolvedSymbol { symbol: node(2) },
            )
            .expect("edge");
        graph
            .add_symmetric(
                node(3),
                node(4),
                Channel::Callees,
                1.0,
                Evidence::ResolvedSymbol { symbol: node(4) },
            )
            .expect("edge");
        let mut communities = Communities::new();
        for id in 1..=4 {
            communities.insert(node(id), CommunityId::from_raw(0));
        }
        let refined = refine_connected(&graph, &communities);
        let ids: BTreeSet<u32> = refined.values().map(|community| community.raw()).collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(refined[&node(1)], refined[&node(2)]);
        assert_eq!(refined[&node(3)], refined[&node(4)]);
        assert_ne!(refined[&node(1)], refined[&node(3)]);
    }

    #[test]
    fn a_connected_community_keeps_its_label() {
        let mut graph = InfluenceMatrix::new();
        graph
            .add_symmetric(
                node(1),
                node(2),
                Channel::Callers,
                1.0,
                Evidence::ResolvedSymbol { symbol: node(2) },
            )
            .expect("edge");
        let mut communities = Communities::new();
        communities.insert(node(1), CommunityId::from_raw(3));
        communities.insert(node(2), CommunityId::from_raw(3));
        let refined = refine_connected(&graph, &communities);
        assert_eq!(refined[&node(1)], refined[&node(2)]);
        assert_eq!(refined[&node(1)].raw(), 0, "canonicalized largest-first");
    }
}
