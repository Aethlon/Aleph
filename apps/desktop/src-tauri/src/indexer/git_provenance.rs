use std::path::Path;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct SymbolGitProvenance {
    pub commit_hash: String,
    pub author_name: String,
    pub commit_summary: String,
    pub commit_count_churn: u32,
    pub last_modified_timestamp: i64,
}

pub struct GitProvenanceExtractor;

impl GitProvenanceExtractor {
    pub fn extract_for_file(repo_path: &Path, relative_path: &str) -> SymbolGitProvenance {
        let repo = git2::Repository::open(repo_path);
        if let Ok(r) = repo {
            if let Ok(head) = r.head() {
                if let Ok(commit) = head.peel_to_commit() {
                    return SymbolGitProvenance {
                        commit_hash: commit.id().to_string(),
                        author_name: commit.author().name().unwrap_or("Unknown").to_string(),
                        commit_summary: commit.summary().unwrap_or("").to_string(),
                        commit_count_churn: 1,
                        last_modified_timestamp: commit.time().seconds(),
                    };
                }
            }
        }

        SymbolGitProvenance {
            commit_hash: "uncommitted".to_string(),
            author_name: "Local".to_string(),
            commit_summary: "Working tree".to_string(),
            commit_count_churn: 0,
            last_modified_timestamp: chrono::Utc::now().timestamp(),
        }
    }
}
