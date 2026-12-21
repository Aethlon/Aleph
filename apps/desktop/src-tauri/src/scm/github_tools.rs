//! Agent-facing GitHub source-control tool.
//!
//! Reuses the encrypted SCM provider connections and the GitHub provider in
//! `scm::providers`, so agents/bots never see tokens and cannot bypass the
//! normal approval gate for write operations.

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::scm::credentials::{list_connections, resolve_auth_for_host};
use crate::scm::providers::{provider_impl, remote_context_for_path};
use crate::scm::types::{
    ScmCommentInput, ScmCreatePrInput, ScmMergePrInput, ScmProviderKind, ScmReviewInput,
};

pub const READ_OPS: &[&str] = &["list_connected", "list_prs", "get_pr"];

pub fn github_op(args: &Value) -> String {
    args.get("op")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("list_prs")
        .to_ascii_lowercase()
}

pub fn github_op_is_read(op: &str) -> bool {
    READ_OPS.contains(&op)
}

fn parse_u64(args: &Value, key: &str) -> Result<u64, String> {
    let value = args
        .get(key)
        .ok_or_else(|| format!("github op requires '{key}'."))?;
    if let Some(number) = value.as_u64() {
        return Ok(number);
    }
    value
        .as_str()
        .and_then(|text| text.trim().trim_start_matches('#').parse::<u64>().ok())
        .ok_or_else(|| format!("github '{key}' must be a pull request number."))
}

fn required_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("github op requires '{key}'."))
}

fn optional_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn resolve_context(repo_path: &str) -> Result<crate::scm::providers::RepoRemoteContext, String> {
    match remote_context_for_path(repo_path) {
        Ok(ctx) => Ok(ctx),
        Err(first) => {
            // A fresh project may not be in the SCM registry yet; register it
            // once and retry so agents can work without manual SCM setup.
            let _ = crate::scm::registry::add_repository(repo_path)?;
            remote_context_for_path(repo_path).map_err(|_| first)
        }
    }
}

fn audit_github_call(app: &AppHandle, op: &str, repo: &str, pr: Option<u64>, detail: &str) {
    let Ok(conn) = crate::db::get_global_db_connection(app) else {
        return;
    };
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS github_agent_audit (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           op TEXT NOT NULL,
           repo TEXT NOT NULL,
           pr_number INTEGER,
           detail TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL
         );",
    );
    let _ = conn.execute(
        "INSERT INTO github_agent_audit (op, repo, pr_number, detail, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            op,
            repo,
            pr.map(|n| n as i64),
            detail,
            chrono::Utc::now().timestamp_millis()
        ],
    );
}

/// Execute the `github` agent tool. Returns compact JSON text.
pub async fn agent_github_tool(
    app: &AppHandle,
    sandbox_root: &str,
    args: Value,
) -> Result<String, String> {
    let op = github_op(&args);
    if op == "list_connected" || op == "status" {
        let connections = list_connections()?
            .into_iter()
            .filter(|conn| conn.provider == ScmProviderKind::Github)
            .map(|conn| {
                json!({
                    "id": conn.id,
                    "label": conn.label,
                    "host": conn.host,
                    "account": conn.account,
                    "auth_kind": conn.auth_kind.as_str(),
                    "connected": conn.connected,
                    "scopes": conn.scopes,
                })
            })
            .collect::<Vec<_>>();
        return serde_json::to_string_pretty(&json!({ "connections": connections }))
            .map_err(|error| error.to_string());
    }

    let repo_path = optional_str(&args, "repo_path")
        .or_else(|| optional_str(&args, "repoPath"))
        .unwrap_or_else(|| sandbox_root.to_string());
    let ctx = resolve_context(&repo_path)?;
    if ctx.provider != ScmProviderKind::Github {
        return Err("The github tool only supports repositories hosted on GitHub.".to_string());
    }
    let provider =
        provider_impl(ctx.provider).ok_or_else(|| "GitHub provider is unavailable.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    if auth.token.is_none() {
        return Err(
            "GitHub is not connected. Connect GitHub in Settings -> Source Control (OAuth or PAT) first."
                .to_string(),
        );
    }

    let repo_label = format!("{}/{}", ctx.owner, ctx.repo);
    let result = match op.as_str() {
        "list_prs" | "list_pull_requests" => {
            let state = optional_str(&args, "state").unwrap_or_else(|| "open".to_string());
            let prs = provider.list_prs(&ctx, &auth, &state).await?;
            json!({ "repo": repo_label, "state": state, "pull_requests": prs })
        }
        "get_pr" | "get_pull_request" => {
            let number = parse_u64(&args, "number")?;
            let detail = provider.get_pr_detail(&ctx, &auth, number).await?;
            json!({ "repo": repo_label, "pull_request": detail })
        }
        "create_pr" | "create_pull_request" => {
            let input = ScmCreatePrInput {
                repo_path: repo_path.clone(),
                title: required_str(&args, "title")?,
                body: optional_str(&args, "body").unwrap_or_default(),
                head_branch: required_str(&args, "head_branch")
                    .or_else(|_| required_str(&args, "headBranch"))?,
                base_branch: required_str(&args, "base_branch")
                    .or_else(|_| required_str(&args, "baseBranch"))?,
                draft: args.get("draft").and_then(Value::as_bool).unwrap_or(false),
            };
            let pr = provider.create_pr(&ctx, &auth, &input).await?;
            audit_github_call(
                app,
                &op,
                &repo_label,
                Some(pr.number),
                &format!("opened PR #{} ({})", pr.number, pr.title),
            );
            json!({ "repo": repo_label, "pull_request": pr })
        }
        "review_pr" | "review_pull_request" => {
            let number = parse_u64(&args, "number")?;
            let raw_state = optional_str(&args, "review_state")
                .or_else(|| optional_str(&args, "state"))
                .ok_or_else(|| "github review_pr requires 'state' or 'review_state'.".to_string())?
                .to_ascii_lowercase();
            let state = match raw_state.as_str() {
                "approve" | "approved" => "approve",
                "request_changes" | "request-changes" | "requestchanges" => "request_changes",
                "comment" | "commented" => "comment",
                other => {
                    return Err(format!(
                        "Unknown review state '{other}'. Use approve, request_changes or comment."
                    ))
                }
            };
            let input = ScmReviewInput {
                repo_path: repo_path.clone(),
                number,
                state: state.to_string(),
                body: optional_str(&args, "body").unwrap_or_default(),
            };
            provider.submit_review(&ctx, &auth, &input).await?;
            audit_github_call(app, &op, &repo_label, Some(number), &format!("review: {state}"));
            json!({ "repo": repo_label, "number": number, "review": state, "submitted": true })
        }
        "comment_pr" | "comment_pull_request" => {
            let number = parse_u64(&args, "number")?;
            let input = ScmCommentInput {
                repo_path: repo_path.clone(),
                number,
                body: required_str(&args, "body")?,
                path: optional_str(&args, "path"),
                line: args
                    .get("line")
                    .and_then(Value::as_u64)
                    .map(|value| value as u32),
                side: optional_str(&args, "side"),
                commit_sha: optional_str(&args, "commit_sha")
                    .or_else(|| optional_str(&args, "commitSha")),
            };
            provider.post_comment(&ctx, &auth, &input).await?;
            audit_github_call(app, &op, &repo_label, Some(number), "posted comment");
            json!({ "repo": repo_label, "number": number, "commented": true })
        }
        "merge_pr" | "merge_pull_request" => {
            let number = parse_u64(&args, "number")?;
            let strategy = optional_str(&args, "strategy").unwrap_or_else(|| "squash".to_string());
            if !matches!(strategy.as_str(), "merge" | "squash" | "rebase") {
                return Err("merge strategy must be merge, squash or rebase.".to_string());
            }
            // The agent never gets a force flag: merge proof must pass.
            let detail = provider.get_pr_detail(&ctx, &auth, number).await?;
            let proof = crate::agent::merge_proof::evaluate(
                detail.summary.mergeable,
                detail.summary.has_conflicts,
                &detail.checks,
                &detail.files,
                None,
                matches!(ctx.provider, crate::scm::types::ScmProviderKind::Github),
            );
            if !proof.ready {
                return Err(proof.summary());
            }
            let input = ScmMergePrInput {
                repo_path: repo_path.clone(),
                number,
                strategy: strategy.clone(),
                commit_message: optional_str(&args, "commit_message")
                    .or_else(|| optional_str(&args, "commitMessage")),
                force: false,
            };
            provider.merge_pr(&ctx, &auth, &input).await?;
            audit_github_call(
                app,
                &op,
                &repo_label,
                Some(number),
                &format!("merged PR #{} with {strategy}", number),
            );
            json!({ "repo": repo_label, "number": number, "merged": true, "strategy": strategy })
        }
        other => {
            return Err(format!(
                "Unknown github op '{other}'. Available ops: list_connected, list_prs, get_pr, create_pr, review_pr, comment_pr, merge_pr."
            ))
        }
    };

    serde_json::to_string_pretty(&result).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{github_op, github_op_is_read};

    #[test]
    fn op_defaults_to_list_prs_and_reads_are_classified() {
        assert_eq!(github_op(&serde_json::json!({})), "list_prs");
        assert_eq!(
            github_op(&serde_json::json!({ "op": " GET_PR " })),
            "get_pr"
        );
        assert!(github_op_is_read("list_prs"));
        assert!(github_op_is_read("get_pr"));
        assert!(github_op_is_read("list_connected"));
        assert!(!github_op_is_read("create_pr"));
        assert!(!github_op_is_read("review_pr"));
        assert!(!github_op_is_read("merge_pr"));
    }
}
