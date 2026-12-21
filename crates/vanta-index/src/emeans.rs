//! Deterministic e-means, and the Lloyd baseline it is judged against.
//!
//! e-means is a mini-batch k-means optimizer: EMA centroids, a cosine-decayed
//! step schedule, and distance-aware dead-cluster revival. It is **not** a
//! modularity algorithm and it does not replace Louvain for community
//! detection. In VANTA it is an experiment for node-feature pre-partitioning
//! and memory/note dedupe.
//!
//! The adoption criteria are pre-registered in the release plan. If e-means
//! does not beat Louvain on modularity, coverage and time with deterministic
//! results, Louvain stays and the negative result is published.
//!
//! Everything here is seeded and deterministic: no `rand`, no wall clock, no
//! HashMap iteration in the update loop. Two runs with the same seed and the
//! same features produce the same centroids byte for byte.

use vanta_core::{Channel, SymbolEntity};

use crate::store::StoreRow;

#[derive(Debug, Clone)]
pub struct EMeansConfig {
    pub k: usize,
    pub max_epochs: usize,
    pub seed: u64,
    /// Fraction of points in a mini-batch at the start of training.
    pub batch_fraction: f64,
    /// Revival threshold: a small cluster is only removed when its centroid is
    /// within `epsilon * |C|` squared distance of another centroid.
    pub epsilon: f32,
    pub revival: bool,
}

impl Default for EMeansConfig {
    fn default() -> Self {
        EMeansConfig {
            k: 8,
            max_epochs: 25,
            seed: 0x5EED_1234,
            batch_fraction: 0.10,
            epsilon: 0.01,
            revival: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EMeansResult {
    pub centroids: Vec<Vec<f32>>,
    pub assignments: Vec<u32>,
    pub epochs: usize,
    pub inertia: f64,
    pub revivals: usize,
    pub alive: Vec<bool>,
}

/// SplitMix64. Deterministic, tiny, and good enough for shuffle order.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }
}

fn squared_distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(left, right)| {
            let delta = left - right;
            delta * delta
        })
        .sum()
}

fn nearest(point: &[f32], centroids: &[Vec<f32>], alive: &[bool]) -> Option<usize> {
    centroids
        .iter()
        .enumerate()
        .filter(|(index, _)| alive.get(*index).copied().unwrap_or(false))
        .map(|(index, centroid)| (index, squared_distance(point, centroid)))
        .min_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
        .map(|(index, _)| index)
}

fn pad(point: &[f32], dimensions: usize) -> Vec<f32> {
    let mut out = point.to_vec();
    out.resize(dimensions, 0.0);
    out
}

/// k-means++ seeding, deterministic under a seed.
fn seed_centroids(features: &[Vec<f32>], dimensions: usize, k: usize, seed: u64) -> Vec<Vec<f32>> {
    let mut rng = Rng(seed);
    let mut centroids = Vec::with_capacity(k);
    if features.is_empty() {
        return centroids;
    }
    let first = rng.below(features.len());
    centroids.push(pad(&features[first], dimensions));
    while centroids.len() < k {
        let distances: Vec<f64> = features
            .iter()
            .map(|point| {
                centroids
                    .iter()
                    .map(|centroid| squared_distance(point, centroid) as f64)
                    .fold(f64::INFINITY, f64::min)
            })
            .collect();
        let total: f64 = distances.iter().sum();
        if total <= f64::EPSILON {
            centroids.push(pad(&features[rng.below(features.len())], dimensions));
            continue;
        }
        let mut target = (rng.next_u64() as f64 / u64::MAX as f64) * total;
        let mut chosen = distances.len() - 1;
        for (index, distance) in distances.iter().enumerate() {
            target -= distance;
            if target <= 0.0 {
                chosen = index;
                break;
            }
        }
        centroids.push(pad(&features[chosen], dimensions));
    }
    centroids
}

fn cosine_step(epoch: usize, epochs: usize) -> f32 {
    let progress = if epochs <= 1 {
        1.0
    } else {
        epoch as f32 / (epochs - 1) as f32
    };
    (0.5 * (1.0 + (std::f32::consts::PI * progress).cos())).clamp(0.01, 1.0)
}

/// e-means: EMA centroids and a cosine-decayed step schedule.
pub fn emeans(features: &[Vec<f32>], config: &EMeansConfig) -> EMeansResult {
    let dimensions = features.iter().map(Vec::len).max().unwrap_or(0);
    let k = config.k.max(1);
    if features.is_empty() || dimensions == 0 {
        return EMeansResult {
            centroids: Vec::new(),
            assignments: Vec::new(),
            epochs: 0,
            inertia: 0.0,
            revivals: 0,
            alive: vec![false; k],
        };
    }

    let mut centroids = seed_centroids(features, dimensions, k, config.seed);
    let mut sums = vec![vec![0.0f32; dimensions]; k];
    let mut counts = vec![0.0f32; k];
    let mut alive = vec![true; k];
    let mut revivals = 0usize;
    let mut order: Vec<usize> = (0..features.len()).collect();
    let mut rng = Rng(config.seed ^ 0xA5A5_5A5A);

    for epoch in 0..config.max_epochs {
        // Fisher-Yates with the seeded RNG. A fresh permutation every epoch
        // keeps the mini-batches from following the id order forever.
        for index in (1..order.len()).rev() {
            let swap = rng.below(index + 1);
            order.swap(index, swap);
        }
        let batch_fraction = (config.batch_fraction
            * (1.0 - 0.5 * epoch as f64 / config.max_epochs.max(1) as f64))
            .clamp(0.001, 1.0);
        let batch = ((features.len() as f64 * batch_fraction).ceil() as usize).max(1);
        let step = cosine_step(epoch, config.max_epochs);
        let mut activity = vec![0usize; k];
        for point_index in order.iter().take(batch).copied() {
            let point = pad(&features[point_index], dimensions);
            let Some(cluster) = nearest(&point, &centroids, &alive) else {
                continue;
            };
            activity[cluster] += 1;
            // EMA sufficient statistics: both the numerator and the mass decay
            // at the same rate. Decaying only the sum pulls every centroid
            // toward the origin, which looks like convergence and is not.
            counts[cluster] = counts[cluster] * (1.0 - step) + step;
            for (sum, value) in sums[cluster].iter_mut().zip(&point) {
                *sum = *sum * (1.0 - step) + value * step;
            }
            if counts[cluster] > f32::EPSILON {
                for (centroid, sum) in centroids[cluster].iter_mut().zip(&sums[cluster]) {
                    *centroid = sum / counts[cluster];
                }
            }
        }

        if config.revival {
            for cluster in 0..k {
                if !alive[cluster] {
                    continue;
                }
                let mut nearest_other = f32::INFINITY;
                for other in 0..k {
                    if other != cluster && alive[other] {
                        nearest_other = nearest_other
                            .min(squared_distance(&centroids[cluster], &centroids[other]));
                    }
                }
                // Two centroids on the same point are one cluster with two
                // names. Removing the duplicate raises per-point error by at
                // most d²/|C|, which is zero when d² is zero.
                if nearest_other <= 1e-6 {
                    alive[cluster] = false;
                    activity[cluster] = 0;
                    continue;
                }
                if activity[cluster] > 0 {
                    continue;
                }
                // Distance-aware revival: a dead centroid close to a live one
                // is removed only when d² ≤ ε·|C|; otherwise it is revived on
                // the point it explains worst.
                let threshold = config.epsilon * (counts[cluster] as f32).max(1.0);
                if nearest_other <= threshold {
                    alive[cluster] = false;
                    continue;
                }
                let farthest = features
                    .iter()
                    .map(|point| pad(point, dimensions))
                    .filter(|point| {
                        (0..k).all(|other| {
                            !alive[other]
                                || other == cluster
                                || squared_distance(point, &centroids[other]) > 1e-6
                        })
                    })
                    .max_by(|a, b| {
                        squared_distance(a, &centroids[cluster])
                            .total_cmp(&squared_distance(b, &centroids[cluster]))
                    });
                if let Some(point) = farthest {
                    centroids[cluster] = point.clone();
                    sums[cluster] = point;
                    counts[cluster] = 1.0;
                    activity[cluster] = 1;
                    alive[cluster] = true;
                    revivals += 1;
                } else {
                    // Every point is already covered by another centroid; no
                    // honest revival point exists.
                    alive[cluster] = false;
                }
            }
        }
    }

    let mut assignments = Vec::with_capacity(features.len());
    let mut inertia = 0.0f64;
    for point in features {
        let padded = pad(point, dimensions);
        match nearest(&padded, &centroids, &alive) {
            Some(cluster) => {
                inertia += squared_distance(&padded, &centroids[cluster]) as f64;
                assignments.push(cluster as u32);
            }
            None => assignments.push(u32::MAX),
        }
    }

    EMeansResult {
        centroids,
        assignments,
        epochs: config.max_epochs,
        inertia,
        revivals,
        alive,
    }
}

/// Lloyd's algorithm, the baseline. Same objective, full-batch updates.
pub fn lloyd(features: &[Vec<f32>], k: usize, max_epochs: usize, seed: u64) -> EMeansResult {
    let dimensions = features.iter().map(Vec::len).max().unwrap_or(0);
    let k = k.max(1);
    if features.is_empty() || dimensions == 0 {
        return EMeansResult {
            centroids: Vec::new(),
            assignments: Vec::new(),
            epochs: 0,
            inertia: 0.0,
            revivals: 0,
            alive: vec![false; k],
        };
    }
    let mut centroids = seed_centroids(features, dimensions, k, seed);
    let mut assignments = vec![u32::MAX; features.len()];
    let alive = vec![true; k];
    for _ in 0..max_epochs {
        let mut sums = vec![vec![0.0f64; dimensions]; k];
        let mut counts = vec![0usize; k];
        for (index, point) in features.iter().enumerate() {
            let padded = pad(point, dimensions);
            let cluster = nearest(&padded, &centroids, &alive).unwrap_or(0);
            assignments[index] = cluster as u32;
            counts[cluster] += 1;
            for (sum, value) in sums[cluster].iter_mut().zip(&padded) {
                *sum += *value as f64;
            }
        }
        for cluster in 0..k {
            if counts[cluster] == 0 {
                continue;
            }
            for (centroid, sum) in centroids[cluster].iter_mut().zip(&sums[cluster]) {
                *centroid = (*sum / counts[cluster] as f64) as f32;
            }
        }
    }
    let mut inertia = 0.0f64;
    for (index, point) in features.iter().enumerate() {
        let padded = pad(point, dimensions);
        let cluster = assignments[index] as usize;
        if cluster < centroids.len() {
            inertia += squared_distance(&padded, &centroids[cluster]) as f64;
        }
    }
    EMeansResult {
        centroids,
        assignments,
        epochs: max_epochs,
        inertia,
        revivals: 0,
        alive,
    }
}

/// Deterministic node features: degree profile, channel mix, span, and a name
/// hash. The vector is a *pre-partition* input, never a semantic claim.
pub fn graph_features(rows: &StoreRow, symbols: &[&SymbolEntity]) -> Vec<Vec<f32>> {
    let mut out = vec![vec![0.0f32; 7 + 3 + 7 + 1]; symbols.len()];
    let mut index = std::collections::HashMap::with_capacity(symbols.len());
    for (ordinal, symbol) in symbols.iter().enumerate() {
        index.insert(symbol.id.raw(), ordinal);
    }
    let mut in_degree = vec![0.0f32; symbols.len()];
    let mut out_degree = vec![0.0f32; symbols.len()];
    let mut channels = vec![[0.0f32; 7]; symbols.len()];
    for edge in &rows.edges {
        let Some(&source) = index.get(&edge.source.raw()) else {
            continue;
        };
        let Some(&target) = index.get(&edge.target.raw()) else {
            continue;
        };
        out_degree[source] += 1.0;
        in_degree[target] += 1.0;
        channels[source][edge.channel.index()] += 1.0;
        channels[target][edge.channel.index()] += 1.0;
    }
    for (ordinal, symbol) in symbols.iter().enumerate() {
        let feature = &mut out[ordinal];
        feature[0] = in_degree[ordinal].ln_1p();
        feature[1] = out_degree[ordinal].ln_1p();
        feature[2] = (in_degree[ordinal] + out_degree[ordinal]).ln_1p();
        for channel in 0..7 {
            feature[3 + channel] = channels[ordinal][channel].ln_1p();
        }
        feature[10] = symbol.start_line as f32 / 10_000.0;
        feature[11] = (symbol.end_line.saturating_sub(symbol.start_line)) as f32 / 1_000.0;
        feature[12] = symbol.qualified_name.len() as f32 / 100.0;
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for byte in symbol.name.as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        feature[13] = (hash % 1000) as f32 / 1000.0;
        feature[14] = match symbol.kind {
            vanta_core::SymbolKind::Function => 0.1,
            vanta_core::SymbolKind::Method => 0.2,
            vanta_core::SymbolKind::Struct => 0.3,
            vanta_core::SymbolKind::Class => 0.4,
            vanta_core::SymbolKind::Trait => 0.5,
            vanta_core::SymbolKind::Interface => 0.6,
            vanta_core::SymbolKind::Enum => 0.7,
            vanta_core::SymbolKind::TypeAlias => 0.8,
            _ => 0.9,
        };
        feature[15] = in_degree[ordinal] / (in_degree[ordinal] + out_degree[ordinal] + 1.0);
        feature[16] = channel_mix(&channels[ordinal]);
        feature[17] = 0.0;
    }
    out
}

fn channel_mix(channels: &[f32; 7]) -> f32 {
    let total: f32 = channels.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }
    let entropy = channels
        .iter()
        .filter(|value| **value > 0.0)
        .map(|value| {
            let probability = value / total;
            -probability * probability.ln()
        })
        .sum::<f32>();
    entropy / (7.0f32).ln()
}

pub fn channel_count() -> usize {
    Channel::ALL.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blobs() -> Vec<Vec<f32>> {
        let mut points = Vec::new();
        for cluster in 0..4 {
            for index in 0..40 {
                let jitter = (index as f32) / 100.0;
                points.push(vec![
                    cluster as f32 * 10.0 + jitter,
                    cluster as f32 * 10.0 - jitter,
                    (cluster * 2) as f32 + jitter * 0.5,
                ]);
            }
        }
        points
    }

    #[test]
    fn deterministic_under_a_seed() {
        let features = blobs();
        let config = EMeansConfig {
            k: 4,
            max_epochs: 12,
            seed: 7,
            ..EMeansConfig::default()
        };
        let first = emeans(&features, &config);
        let second = emeans(&features, &config);
        assert_eq!(first.assignments, second.assignments);
        assert_eq!(first.centroids, second.centroids);
        assert_eq!(first.inertia, second.inertia);
    }

    #[test]
    fn finds_the_obvious_blobs() {
        let features = blobs();
        let config = EMeansConfig {
            k: 4,
            max_epochs: 40,
            batch_fraction: 0.25,
            seed: 7,
            ..EMeansConfig::default()
        };
        let result = emeans(&features, &config);
        let mut distinct = result.assignments.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 4);
        let baseline = lloyd(&features, 4, 40, 7);
        assert!(
            result.inertia <= baseline.inertia * 1.6 + 1.0,
            "emeans {} vs lloyd {}",
            result.inertia,
            baseline.inertia
        );
    }

    #[test]
    fn empty_input_is_empty_not_a_panic() {
        let result = emeans(&[], &EMeansConfig::default());
        assert!(result.assignments.is_empty());
        assert!(result.centroids.is_empty());
    }

    #[test]
    fn dead_clusters_are_revived_or_removed() {
        let features = blobs();
        let config = EMeansConfig {
            k: 8,
            max_epochs: 6,
            seed: 3,
            ..EMeansConfig::default()
        };
        let result = emeans(&features, &config);
        assert!(result.alive.iter().any(|alive| *alive));
        assert_eq!(
            result
                .assignments
                .iter()
                .filter(|id| **id == u32::MAX)
                .count(),
            0
        );
    }
}
