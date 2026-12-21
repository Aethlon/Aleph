//! Dependency-aware file relevance from VANTA's graph.
//!
//! Ranking walks the snapshot's edges outward from seed files, so a file that
//! imports or is imported by the changed code ranks above an unrelated one.
//! Without a matching seed it degrades to name matching. Costs one snapshot
//! read and one bounded BFS; it never builds or refreshes the index.

use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use super::graph::Snapshot;

pub const MAX_DEPTH: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelevanceHit {
    pub path: String,
    pub score: f64,
    pub distance: Option<usize>,
    pub reason: String,
}

fn normalized(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches("./")
        .to_lowercase()
}

fn matches_seed(file: &str, seed: &str) -> bool {
    let file = normalized(file);
    let seed = normalized(seed);
    file == seed || file.ends_with(&format!("/{seed}")) || seed.ends_with(&format!("/{file}"))
}

fn token_overlap(goal: &str, path: &str) -> f64 {
    let tokens: Vec<String> = goal
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| token.len() >= 3)
        .map(str::to_string)
        .collect();
    if tokens.is_empty() {
        return 0.0;
    }
    let path = path.to_lowercase();
    let hits = tokens
        .iter()
        .filter(|token| path.contains(token.as_str()))
        .count();
    hits as f64 / tokens.len() as f64
}

fn entity_files(snapshot: &Snapshot) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for entity in snapshot.entities() {
        if let Some(row) = snapshot.symbol_row(*entity) {
            if let Some(file) = row.file {
                out.entry(row.id).or_insert(file);
            }
        }
    }
    out
}

/// Rank files by graph distance from the seeds, then by goal-name overlap.
pub fn rank_files(
    snapshot: &Snapshot,
    seeds: &[String],
    goal: &str,
    limit: usize,
) -> Vec<RelevanceHit> {
    let files = entity_files(snapshot);
    if files.is_empty() {
        return Vec::new();
    }
    let triples = snapshot.edge_triples();
    let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
    for (src, dst, _) in &triples {
        if files.contains_key(src) && files.contains_key(dst) {
            adjacency
                .entry(src.as_str())
                .or_default()
                .push(dst.as_str());
            adjacency
                .entry(dst.as_str())
                .or_default()
                .push(src.as_str());
        }
    }

    let mut best: HashMap<String, usize> = HashMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for (id, file) in &files {
        if seeds.iter().any(|seed| matches_seed(file, seed)) {
            seen.insert(id.clone());
            queue.push_back((id.clone(), 0));
            best.insert(file.clone(), 0);
        }
    }

    if queue.is_empty() {
        // No seed is in the index: fall back to matching the goal against paths.
        for file in snapshot.file_paths() {
            if token_overlap(goal, &file) > 0.0 {
                best.insert(file, MAX_DEPTH + 1);
            }
        }
    } else {
        while let Some((id, depth)) = queue.pop_front() {
            if depth >= MAX_DEPTH {
                continue;
            }
            let Some(neighbors) = adjacency.get(id.as_str()) else {
                continue;
            };
            for next in neighbors {
                if !seen.insert((*next).to_string()) {
                    continue;
                }
                let next_depth = depth + 1;
                if let Some(file) = files.get(*next) {
                    let slot = best.entry(file.clone()).or_insert(next_depth);
                    if next_depth < *slot {
                        *slot = next_depth;
                    }
                }
                queue.push_back(((*next).to_string(), next_depth));
            }
        }
    }

    let mut hits: Vec<RelevanceHit> = best
        .into_iter()
        .map(|(path, distance)| {
            let depth_score = match distance {
                0 => 1.0,
                1 => 0.6,
                2 => 0.35,
                _ => 0.2,
            };
            let overlap = token_overlap(goal, &path);
            let reason = if distance == 0 {
                "seed file"
            } else if distance > MAX_DEPTH {
                "name match"
            } else if overlap > 0.0 {
                "dependency and goal match"
            } else {
                "dependency"
            };
            RelevanceHit {
                path,
                score: depth_score + overlap * 0.3,
                distance: Some(distance.min(MAX_DEPTH)),
                reason: reason.to_string(),
            }
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.path.cmp(&b.path))
    });
    hits.truncate(limit.max(1));
    hits
}

#[cfg(test)]
mod tests {
    use super::super::graph::Snapshot;
    use super::super::service::VantaService;
    use super::*;

    fn snapshot() -> Snapshot {
        let mut service = VantaService::in_memory().expect("in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/auth.rs".to_string(),
                "pub fn verify_token(t: u8) -> bool { t > 0 }\n".to_string(),
            ),
            (
                "src/handler.rs".to_string(),
                "pub fn login() { let _ = crate::auth::verify_token(1); }\n".to_string(),
            ),
            (
                "src/unrelated.rs".to_string(),
                "pub fn helper() -> u8 { 7 }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("fixture parses");
        Snapshot::build(&service).expect("snapshot")
    }

    #[test]
    fn dependency_distance_beats_unrelated_files() {
        let hits = rank_files(&snapshot(), &["src/auth.rs".to_string()], "verify", 10);
        assert_eq!(hits[0].path, "src/auth.rs");
        assert_eq!(hits[0].distance, Some(0));
        let handler = hits
            .iter()
            .find(|hit| hit.path == "src/handler.rs")
            .expect("dependent file is ranked");
        assert_eq!(handler.distance, Some(1));
        assert!(!hits.iter().any(|hit| hit.path == "src/unrelated.rs"));
    }

    #[test]
    fn an_unknown_seed_falls_back_to_name_matching() {
        let hits = rank_files(
            &snapshot(),
            &["src/nowhere.rs".to_string()],
            "auth token",
            10,
        );
        assert!(hits.iter().any(|hit| hit.path == "src/auth.rs"));
        assert!(hits.iter().all(|hit| hit.reason == "name match"));
    }

    #[test]
    fn the_limit_is_respected() {
        let hits = rank_files(&snapshot(), &["src/auth.rs".to_string()], "fix", 1);
        assert_eq!(hits.len(), 1);
    }
}
