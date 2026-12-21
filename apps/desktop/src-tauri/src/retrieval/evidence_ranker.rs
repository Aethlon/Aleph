use crate::retrieval::evidence_node::EvidenceNode;
use std::collections::HashSet;

pub struct EvidenceRanker {
    active_file: Option<String>,
    open_files: HashSet<String>,
    symbol_terms: HashSet<String>,
    concept_terms: HashSet<String>,
}

impl EvidenceRanker {
    pub fn new(
        active_file: Option<String>,
        open_files: &[String],
        symbol_terms: &[String],
        concept_terms: &[String],
    ) -> Self {
        Self {
            active_file,
            open_files: open_files.iter().cloned().collect(),
            symbol_terms: symbol_terms.iter().map(|s| s.to_lowercase()).collect(),
            concept_terms: concept_terms.iter().map(|s| s.to_lowercase()).collect(),
        }
    }

    pub fn rank_nodes(&self, nodes: &mut [EvidenceNode]) {
        for node in nodes.iter_mut() {
            let mut score = node.importance_score;

            // 1. Active and open files boost
            if Some(&node.file_path) == self.active_file.as_ref() {
                score += 1.5;
            } else if self.open_files.contains(&node.file_path) {
                score += 0.8;
            }

            // 2. Query terms match boost
            let name_lower = node.name.to_lowercase();
            let file_path_lower = node.file_path.to_lowercase();

            let mut symbol_matches = 0;
            for term in &self.symbol_terms {
                if name_lower.contains(term) || file_path_lower.contains(term) {
                    symbol_matches += 1;
                }
            }
            score += 2.0 * symbol_matches as f32;

            let mut concept_matches = 0;
            for term in &self.concept_terms {
                if name_lower.contains(term) || file_path_lower.contains(term) {
                    concept_matches += 1;
                }
                if let Some(ref content) = node.content {
                    if content.to_lowercase().contains(term) {
                        concept_matches += 1;
                    }
                }
            }
            score += 0.8 * concept_matches as f32;

            // 3. Penalize noise files unless explicitly queried
            let filename = std::path::Path::new(&node.file_path)
                .file_name()
                .map(|f| f.to_string_lossy().to_lowercase())
                .unwrap_or_default();

            let is_noise = [
                "readme.md",
                "cargo.lock",
                "package-lock.json",
                "yarn.lock",
                "pnpm-lock.yaml",
                "makefile",
                "dockerfile",
                "tsconfig.json",
                "cargo.toml",
                "package.json",
                "webpack.config.js",
                "vite.config.ts",
                "vite.config.js",
                "eslint.config.js",
            ]
            .iter()
            .any(|&noise| filename == noise);

            if is_noise {
                let query_mentions_config = [
                    "config",
                    "build",
                    "typescript",
                    "vite",
                    "eslint",
                    "compiler",
                    "tsconfig",
                    "cargo",
                    "package",
                ]
                .iter()
                .any(|&c| self.symbol_terms.contains(c) || self.concept_terms.contains(c));

                if !query_mentions_config {
                    score *= 0.01; // Hard 99% penalty to eliminate them!
                }
            }

            node.importance_score = score;
        }

        nodes.sort_by(|a, b| {
            b.importance_score
                .partial_cmp(&a.importance_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}
