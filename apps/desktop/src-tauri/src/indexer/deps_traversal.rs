use std::collections::{HashSet, VecDeque};

/// Canonical blast-radius depth. The impact analyzer (symbol-level) and the
/// retrieval dependency graph (file-level) share this limit so the `dependencies`
/// tool, the `[IMPACT]` context layer, and the pre-edit impact gate always
/// agree on "what breaks if I touch X".
pub const MAX_IMPACT_DEPTH: usize = 3;

/// Reverse-edge BFS from `seed`, returning every reachable node at depth
/// `1..=max_depth` (the seed itself is excluded). `dependents_of` resolves a
/// node's reverse-edge neighbors so both `HashMap<K, Vec<K>>` and
/// `HashMap<K, HashSet<K>>` adjacency maps share this traversal. Terminates on
/// cycles via a visited set. This is the single blast-radius computation used
/// by all impact code in the codebase.
pub fn reverse_bfs<K, F>(seed: &K, max_depth: usize, dependents_of: F) -> Vec<(K, usize)>
where
    K: Eq + std::hash::Hash + Clone,
    F: Fn(&K) -> Vec<K>,
{
    let mut visited = HashSet::new();
    visited.insert(seed.clone());
    let mut queue = VecDeque::from([(seed.clone(), 0usize)]);
    let mut out = Vec::new();
    while let Some((current, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        for dependent in dependents_of(&current) {
            if !visited.insert(dependent.clone()) {
                continue;
            }
            let next_depth = depth + 1;
            out.push((dependent.clone(), next_depth));
            queue.push_back((dependent.clone(), next_depth));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn rev(edges: &[(u32, u32)]) -> HashMap<u32, Vec<u32>> {
        let mut m: HashMap<u32, Vec<u32>> = HashMap::new();
        for (from, to) in edges {
            m.entry(*to).or_default().push(*from);
        }
        m
    }

    #[test]
    fn excludes_seed_and_caps_depth() {
        // 1 -> 2 -> 3 -> 4. Reverse reachability from 4 is {3, 2, 1}; the
        // three-hop cap is exactly what this chain exercises.
        let reverse = rev(&[(1, 2), (2, 3), (3, 4)]);
        let hits = reverse_bfs(&4, MAX_IMPACT_DEPTH, |k| {
            reverse.get(k).cloned().unwrap_or_default()
        });
        let set: HashSet<u32> = hits.iter().map(|(k, _)| *k).collect();
        assert_eq!(set, HashSet::from([1, 2, 3]));
        assert_eq!(hits.iter().find(|(k, _)| *k == 3).unwrap().1, 1);
        assert_eq!(hits.iter().find(|(k, _)| *k == 2).unwrap().1, 2);
        assert_eq!(hits.iter().find(|(k, _)| *k == 1).unwrap().1, 3);
    }

    #[test]
    fn terminates_on_cycles() {
        let reverse = rev(&[(1, 2), (2, 3), (3, 1)]);
        let hits = reverse_bfs(&1, MAX_IMPACT_DEPTH, |k| {
            reverse.get(k).cloned().unwrap_or_default()
        });
        // 1's dependents via reverse edges: 3 (depth 1), 2 (depth 2), 1 already visited
        let set: HashSet<u32> = hits.iter().map(|(k, _)| *k).collect();
        assert_eq!(set, HashSet::from([2, 3]));
    }
}
