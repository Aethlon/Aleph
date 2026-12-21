use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RankingWeights {
    pub importance: f64,
    pub recency: f64,
    pub dependency_distance: f64,
    pub domain_relevance: f64,
    pub pattern_match: f64,
    pub constraint_overlap: f64,
    pub confidence: f64,
    pub usage_frequency: f64,
    pub similarity_score: f64,
    pub git_churn: f64,
}

impl Default for RankingWeights {
    fn default() -> Self {
        Self {
            importance: 0.15,
            recency: 0.10,
            dependency_distance: 0.10,
            domain_relevance: 0.10,
            pattern_match: 0.10,
            constraint_overlap: 0.10,
            confidence: 0.10,
            usage_frequency: 0.10,
            similarity_score: 0.10,
            git_churn: 0.05,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FactorScoreBreakdown {
    pub factor_name: String,
    pub raw_score: f64,
    pub weight: f64,
    pub weighted_score: f64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct RankedItem<T> {
    pub item: T,
    pub score: f64,
    pub boost_factors: Vec<String>,
    pub breakdown: Vec<FactorScoreBreakdown>,
}

pub struct TenFactorRanker;

impl TenFactorRanker {
    #[allow(clippy::too_many_arguments)]
    pub fn compute_score(
        weights: &RankingWeights,
        importance: f64,
        recency: f64,
        dependency_distance: f64,
        domain_relevance: f64,
        pattern_match: f64,
        constraint_overlap: f64,
        confidence: f64,
        usage_frequency: f64,
        similarity_score: f64,
        git_churn: f64,
    ) -> (f64, Vec<FactorScoreBreakdown>) {
        let factors = vec![
            ("importance", importance, weights.importance),
            ("recency", recency, weights.recency),
            (
                "dependency_distance",
                dependency_distance,
                weights.dependency_distance,
            ),
            (
                "domain_relevance",
                domain_relevance,
                weights.domain_relevance,
            ),
            ("pattern_match", pattern_match, weights.pattern_match),
            (
                "constraint_overlap",
                constraint_overlap,
                weights.constraint_overlap,
            ),
            ("confidence", confidence, weights.confidence),
            ("usage_frequency", usage_frequency, weights.usage_frequency),
            (
                "similarity_score",
                similarity_score,
                weights.similarity_score,
            ),
            ("git_churn", git_churn, weights.git_churn),
        ];

        let mut total_score = 0.0;
        let mut breakdown = Vec::new();

        for (name, raw, w) in factors {
            let weighted = raw * w;
            total_score += weighted;
            breakdown.push(FactorScoreBreakdown {
                factor_name: name.to_string(),
                raw_score: raw,
                weight: w,
                weighted_score: weighted,
            });
        }

        (total_score, breakdown)
    }

    pub fn tune_weights_for_repo(
        conn: &Connection,
        repo_path: &str,
        helpful_factors: &[String],
    ) -> Result<RankingWeights, String> {
        let mut weights = Self::get_weights_for_repo(conn, repo_path)?;
        let step = 0.02;

        for factor in helpful_factors {
            match factor.as_str() {
                "importance" => weights.importance = (weights.importance + step).min(0.4),
                "recency" => weights.recency = (weights.recency + step).min(0.3),
                "similarity_score" => {
                    weights.similarity_score = (weights.similarity_score + step).min(0.4)
                }
                _ => {}
            }
        }

        let json_str = serde_json::to_string(&weights).map_err(|e| e.to_string())?;
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO ranking_weights (repo_path, weights_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(repo_path) DO UPDATE SET weights_json = ?2, updated_at = ?3",
            params![repo_path, json_str, now],
        )
        .map_err(|e| e.to_string())?;

        Ok(weights)
    }

    pub fn get_weights_for_repo(
        conn: &Connection,
        repo_path: &str,
    ) -> Result<RankingWeights, String> {
        let mut stmt = conn
            .prepare("SELECT weights_json FROM ranking_weights WHERE repo_path = ?1")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![repo_path]).map_err(|e| e.to_string())?;

        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let json_str: String = row.get(0).map_err(|e| e.to_string())?;
            if let Ok(w) = serde_json::from_str(&json_str) {
                return Ok(w);
            }
        }
        Ok(RankingWeights::default())
    }
}

pub fn rank_by_term_overlap<T, F, G>(
    items: Vec<T>,
    query: &str,
    extract_text: F,
    created_at_ms: G,
) -> Vec<RankedItem<T>>
where
    F: Fn(&T) -> String,
    G: Fn(&T) -> Option<i64>,
{
    const RECENCY_WINDOW_MS: i64 = 30 * 24 * 60 * 60 * 1000;
    let now = chrono::Utc::now().timestamp_millis();
    let query_terms: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();
    let weights = RankingWeights::default();

    let mut ranked: Vec<RankedItem<T>> = items
        .into_iter()
        .map(|item| {
            let text = extract_text(&item).to_lowercase();
            let mut score: f64 = 0.0f64;
            let mut boosts = Vec::new();
            for term in &query_terms {
                if text.contains(term) {
                    score += 1.0f64;
                    boosts.push(format!("term:{}", term));
                }
            }
            if text.contains(&query.to_lowercase()) {
                score += 2.0f64;
                boosts.push("exact_match".into());
            }

            let sim_ratio: f64 = (score / 5.0f64).min(1.0f64);

            let recency = created_at_ms(&item)
                .map(|ts| (1.0 - (now - ts) as f64 / RECENCY_WINDOW_MS as f64).clamp(0.0, 1.0))
                .unwrap_or(1.0);

            let (final_score, breakdown) = TenFactorRanker::compute_score(
                &weights, 0.5, recency, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, sim_ratio, 0.1,
            );

            RankedItem {
                item,
                score: final_score,
                boost_factors: boosts,
                breakdown,
            }
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    ranked
}
