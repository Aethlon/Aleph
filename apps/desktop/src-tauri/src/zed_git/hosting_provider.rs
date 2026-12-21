use crate::zed_git::remote::detect_hosting_provider;
use crate::zed_git::types::PullRequest;
use serde::{Deserialize, Serialize};

pub fn list_open_prs(dir: &str) -> Result<Vec<PullRequest>, String> {
    let remotes = crate::zed_git::remote::fetch_remotes(dir)?;

    // Try each remote to find PRs
    for remote in &remotes {
        if let Some((provider, owner, repo)) = detect_hosting_provider(&remote.fetch_url) {
            match provider.as_str() {
                "github" => return list_github_prs(&owner, &repo),
                "gitlab" => return list_gitlab_mrs(&owner, &repo),
                _ => continue,
            }
        }
    }

    Err("No supported hosting provider found in remotes".to_string())
}

pub fn create_pr(
    dir: &str,
    title: &str,
    body: &str,
    head: &str,
    base: &str,
) -> Result<String, String> {
    let remotes = crate::zed_git::remote::fetch_remotes(dir)?;

    for remote in &remotes {
        if let Some((provider, owner, repo)) = detect_hosting_provider(&remote.fetch_url) {
            match provider.as_str() {
                "github" => return create_github_pr(&owner, &repo, title, body, head, base),
                "gitlab" => return create_gitlab_mr(&owner, &repo, title, body, head, base),
                _ => continue,
            }
        }
    }

    Err("No supported hosting provider found in remotes".to_string())
}

fn list_github_prs(owner: &str, repo: &str) -> Result<Vec<PullRequest>, String> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/pulls?state=open",
        owner, repo
    );

    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let mut request = client.get(&url);
    if let Ok(token) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
        if !token.trim().is_empty() {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
    }
    let resp = request
        .send()
        .map_err(|e| format!("Failed to fetch PRs: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "GitHub API error: {} - {}",
            resp.status(),
            resp.text().unwrap_or_default()
        ));
    }

    let prs: Vec<serde_json::Value> = resp
        .json()
        .map_err(|e| format!("Failed to parse PRs: {}", e))?;

    let mut result = Vec::new();
    for pr in prs {
        result.push(PullRequest {
            title: pr["title"].as_str().unwrap_or("").to_string(),
            url: pr["html_url"].as_str().unwrap_or("").to_string(),
            number: pr["number"].as_u64().unwrap_or(0),
            author: pr["user"]["login"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            state: pr["state"].as_str().unwrap_or("open").to_string(),
            body: pr["body"].as_str().unwrap_or("").to_string(),
            head_branch: pr["head"]["ref"].as_str().unwrap_or("").to_string(),
            base_branch: pr["base"]["ref"].as_str().unwrap_or("").to_string(),
            head_sha: pr["head"]["sha"].as_str().map(str::to_string),
        });
    }

    Ok(result)
}

fn create_github_pr(
    owner: &str,
    repo: &str,
    title: &str,
    body: &str,
    head: &str,
    base: &str,
) -> Result<String, String> {
    let url = format!("https://api.github.com/repos/{}/{}/pulls", owner, repo);

    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let payload = serde_json::json!({
        "title": title,
        "body": body,
        "head": head,
        "base": base,
    });

    // Try with token from env var
    let token = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN"));

    let mut req = client.post(&url).json(&payload);

    if let Ok(ref t) = token {
        req = req.header("Authorization", format!("Bearer {}", t));
    }

    let resp = req
        .send()
        .map_err(|e| format!("Failed to create PR: {}", e))?;
    let status = resp.status();
    let status_code = status.as_u16();

    if !status.is_success() {
        let body_text = resp.text().unwrap_or_default();
        // If we got 401/403 and had no token, tell the user
        if token.is_err() && (status_code == 401 || status_code == 403) {
            return Err("GitHub API requires authentication. Set GITHUB_TOKEN or GH_TOKEN environment variable.".to_string());
        }
        return Err(format!("GitHub API error: {} - {}", status, body_text));
    }

    let result: serde_json::Value = resp
        .json()
        .map_err(|e| format!("Failed to parse response: {}", e))?;
    let pr_url = result["html_url"].as_str().unwrap_or("").to_string();

    Ok(pr_url)
}

fn list_gitlab_mrs(owner: &str, repo: &str) -> Result<Vec<PullRequest>, String> {
    let encoded_path = format!("{}/{}", owner, repo);
    let url = format!(
        "https://gitlab.com/api/v4/projects/{}/merge_requests?state=opened",
        urlencoding::encode(&encoded_path)
    );

    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let mut request = client.get(&url);
    if let Ok(token) = std::env::var("GITLAB_TOKEN").or_else(|_| std::env::var("GL_TOKEN")) {
        if !token.trim().is_empty() {
            request = request.header("PRIVATE-TOKEN", token);
        }
    }
    let resp = request
        .send()
        .map_err(|e| format!("Failed to fetch merge requests: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "GitLab API error: {} - {}",
            resp.status(),
            resp.text().unwrap_or_default()
        ));
    }

    let mrs: Vec<serde_json::Value> = resp
        .json()
        .map_err(|e| format!("Failed to parse merge requests: {}", e))?;

    let mut result = Vec::new();
    for mr in mrs {
        result.push(PullRequest {
            title: mr["title"].as_str().unwrap_or("").to_string(),
            url: mr["web_url"].as_str().unwrap_or("").to_string(),
            number: mr["iid"].as_u64().unwrap_or(0),
            author: mr["author"]["name"]
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            state: mr["state"].as_str().unwrap_or("opened").to_string(),
            body: mr["description"].as_str().unwrap_or("").to_string(),
            head_branch: mr["source_branch"].as_str().unwrap_or("").to_string(),
            base_branch: mr["target_branch"].as_str().unwrap_or("").to_string(),
            head_sha: mr["sha"].as_str().map(str::to_string),
        });
    }

    Ok(result)
}

fn create_gitlab_mr(
    owner: &str,
    repo: &str,
    title: &str,
    body: &str,
    head: &str,
    base: &str,
) -> Result<String, String> {
    let encoded_path = format!("{}/{}", owner, repo);
    let url = format!(
        "https://gitlab.com/api/v4/projects/{}/merge_requests",
        urlencoding::encode(&encoded_path)
    );

    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {}", e))?;

    let payload = serde_json::json!({
        "title": title,
        "description": body,
        "source_branch": head,
        "target_branch": base,
    });

    let token = std::env::var("GITLAB_TOKEN").or_else(|_| std::env::var("GL_TOKEN"));

    let mut req = client.post(&url).json(&payload);
    if let Ok(ref t) = token {
        req = req.header("PRIVATE-TOKEN", t);
    }

    let resp = req
        .send()
        .map_err(|e| format!("Failed to create MR: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!(
            "GitLab API error: {} - {}",
            resp.status(),
            resp.text().unwrap_or_default()
        ));
    }

    let result: serde_json::Value = resp
        .json()
        .map_err(|e| format!("Failed to parse response: {}", e))?;
    Ok(result["web_url"].as_str().unwrap_or("").to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostedReviewComment {
    #[serde(default)]
    pub id: String,
    pub path: String,
    pub line: u32,
    /// "new" or "old" - the side of the diff the note is anchored to.
    #[serde(default = "default_side")]
    pub side: String,
    pub body: String,
}

fn default_side() -> String {
    "new".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct HostedCommentResult {
    pub local_id: String,
    pub path: String,
    pub line: u32,
    pub side: String,
    pub ok: bool,
    pub url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostedReviewResult {
    pub provider: String,
    pub pr_number: u64,
    pub pr_url: String,
    pub posted: usize,
    pub failed: usize,
    pub comments: Vec<HostedCommentResult>,
}

fn github_review_comment_payload(
    comment: &HostedReviewComment,
    head_sha: &str,
) -> serde_json::Value {
    serde_json::json!({
        "body": comment.body,
        "commit_id": head_sha,
        "path": comment.path,
        "line": comment.line,
        "side": if comment.side == "old" { "LEFT" } else { "RIGHT" },
    })
}

fn gitlab_position_payload(
    comment: &HostedReviewComment,
    base_sha: &str,
    head_sha: &str,
    start_sha: &str,
) -> serde_json::Value {
    let mut position = serde_json::json!({
        "position_type": "text",
        "base_sha": base_sha,
        "head_sha": head_sha,
        "start_sha": start_sha,
        "new_path": comment.path,
        "old_path": comment.path,
    });
    if comment.side == "old" {
        position["old_line"] = serde_json::json!(comment.line);
    } else {
        position["new_line"] = serde_json::json!(comment.line);
    }
    position
}

/// Post review notes to the PR/MR whose head branch is `head_branch`.
///
/// Inline comments are attempted first. GitHub/GitLab reject an inline anchor
/// that is not on the current diff (or a stale head SHA), so each failure falls
/// back to a regular PR/MR note carrying `path:line`, and the per-comment
/// result says which path was used.
pub fn post_review_comments(
    dir: &str,
    head_branch: &str,
    comments: Vec<HostedReviewComment>,
) -> Result<HostedReviewResult, String> {
    if head_branch.trim().is_empty() {
        return Err("head branch is required".to_string());
    }
    if comments.is_empty() {
        return Err("no review notes to publish".to_string());
    }
    let remotes = crate::zed_git::remote::fetch_remotes(dir)?;
    for remote in &remotes {
        if let Some((provider, owner, repo)) = detect_hosting_provider(&remote.fetch_url) {
            match provider.as_str() {
                "github" => {
                    return post_github_review_comments(&owner, &repo, head_branch, comments)
                }
                "gitlab" => {
                    return post_gitlab_review_comments(&owner, &repo, head_branch, comments)
                }
                _ => continue,
            }
        }
    }
    Err("No supported hosting provider found in remotes".to_string())
}

fn post_github_review_comments(
    owner: &str,
    repo: &str,
    head_branch: &str,
    comments: Vec<HostedReviewComment>,
) -> Result<HostedReviewResult, String> {
    let prs = list_github_prs(owner, repo)?;
    let pr = prs
        .into_iter()
        .find(|p| p.head_branch == head_branch)
        .ok_or_else(|| format!("No open PR found for branch '{head_branch}'"))?;
    let head_sha = pr
        .head_sha
        .clone()
        .ok_or_else(|| "GitHub did not return the PR head commit".to_string())?;
    let token = std::env::var("GITHUB_TOKEN")
        .or_else(|_| std::env::var("GH_TOKEN"))
        .ok()
        .filter(|t| !t.trim().is_empty());
    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

    let mut results = Vec::with_capacity(comments.len());
    for comment in comments {
        let url = format!(
            "https://api.github.com/repos/{}/{}/pulls/{}/comments",
            owner, repo, pr.number
        );
        let mut request = client
            .post(&url)
            .json(&github_review_comment_payload(&comment, &head_sha));
        if let Some(token) = token.as_deref() {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let inline = request.send().map_err(|e| e.to_string());
        let (ok, html_url, error) = match inline {
            Ok(resp) if resp.status().is_success() => {
                let body: serde_json::Value = resp.json().unwrap_or_default();
                (true, body["html_url"].as_str().map(str::to_string), None)
            }
            Ok(resp) => {
                let status = resp.status();
                let text = resp.text().unwrap_or_default();
                // A line that is not in the diff is the common 422. Fall back
                // to a general PR comment instead of losing the review note.
                if status.as_u16() == 422 {
                    post_github_pr_note(&client, owner, repo, pr.number, &comment, token.as_deref())
                } else {
                    (false, None, Some(format!("GitHub API {status}: {text}")))
                }
            }
            Err(e) => (false, None, Some(e)),
        };
        results.push(HostedCommentResult {
            local_id: comment.id,
            path: comment.path,
            line: comment.line,
            side: comment.side,
            ok,
            url: html_url.or_else(|| Some(pr.url.clone())),
            error,
        });
    }
    let posted = results.iter().filter(|r| r.ok).count();
    let failed = results.len() - posted;
    Ok(HostedReviewResult {
        provider: "github".to_string(),
        pr_number: pr.number,
        pr_url: pr.url,
        posted,
        failed,
        comments: results,
    })
}

fn post_github_pr_note(
    client: &reqwest::blocking::Client,
    owner: &str,
    repo: &str,
    number: u64,
    comment: &HostedReviewComment,
    token: Option<&str>,
) -> (bool, Option<String>, Option<String>) {
    let url = format!(
        "https://api.github.com/repos/{}/{}/issues/{}/comments",
        owner, repo, number
    );
    let body = format!(
        "**{}:{} ({})**\n\n{}",
        comment.path, comment.line, comment.side, comment.body
    );
    let mut request = client.post(&url).json(&serde_json::json!({ "body": body }));
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    match request.send() {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().unwrap_or_default();
            (true, body["html_url"].as_str().map(str::to_string), None)
        }
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().unwrap_or_default();
            (
                false,
                None,
                Some(format!("GitHub fallback note {status}: {text}")),
            )
        }
        Err(e) => (false, None, Some(e.to_string())),
    }
}

fn post_gitlab_review_comments(
    owner: &str,
    repo: &str,
    head_branch: &str,
    comments: Vec<HostedReviewComment>,
) -> Result<HostedReviewResult, String> {
    let mrs = list_gitlab_mrs(owner, repo)?;
    let mr = mrs
        .into_iter()
        .find(|p| p.head_branch == head_branch)
        .ok_or_else(|| format!("No open MR found for branch '{head_branch}'"))?;
    let encoded = urlencoding::encode(&format!("{owner}/{repo}")).to_string();
    let token = std::env::var("GITLAB_TOKEN")
        .or_else(|_| std::env::var("GL_TOKEN"))
        .ok()
        .filter(|t| !t.trim().is_empty());
    let client = reqwest::blocking::Client::builder()
        .user_agent("HARU-Git/1.0")
        .build()
        .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

    // The discussions API needs the MR diff refs, which are only on the
    // single-MR endpoint.
    let details_url = format!(
        "https://gitlab.com/api/v4/projects/{encoded}/merge_requests/{}",
        mr.number
    );
    let mut details_req = client.get(&details_url);
    if let Some(token) = token.as_deref() {
        details_req = details_req.header("PRIVATE-TOKEN", token);
    }
    let details: serde_json::Value = details_req
        .send()
        .map_err(|e| format!("Failed to fetch MR details: {e}"))?
        .json()
        .map_err(|e| format!("Failed to parse MR details: {e}"))?;
    let base_sha = details["diff_refs"]["base_sha"].as_str().unwrap_or("");
    let head_sha = details["diff_refs"]["head_sha"]
        .as_str()
        .or_else(|| details["sha"].as_str())
        .unwrap_or("");
    let start_sha = details["diff_refs"]["start_sha"].as_str().unwrap_or("");
    let can_inline = !base_sha.is_empty() && !head_sha.is_empty() && !start_sha.is_empty();

    let mut results = Vec::with_capacity(comments.len());
    for comment in comments {
        let mut ok = false;
        let mut error = None;
        let mut html_url = Some(mr.url.clone());
        if can_inline {
            let url = format!(
                "https://gitlab.com/api/v4/projects/{encoded}/merge_requests/{}/discussions",
                mr.number
            );
            let payload = serde_json::json!({
                "body": comment.body,
                "position": gitlab_position_payload(&comment, base_sha, head_sha, start_sha),
            });
            let mut request = client.post(&url).json(&payload);
            if let Some(token) = token.as_deref() {
                request = request.header("PRIVATE-TOKEN", token);
            }
            match request.send() {
                Ok(resp) if resp.status().is_success() => ok = true,
                Ok(resp) if resp.status().as_u16() == 400 => {
                    error = Some(resp.text().unwrap_or_default());
                }
                Ok(resp) => {
                    error = Some(format!("GitLab API {}", resp.status()));
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
        if !ok {
            let url = format!(
                "https://gitlab.com/api/v4/projects/{encoded}/merge_requests/{}/notes",
                mr.number
            );
            let body = format!(
                "**{}:{} ({})**\n\n{}",
                comment.path, comment.line, comment.side, comment.body
            );
            let mut request = client.post(&url).json(&serde_json::json!({ "body": body }));
            if let Some(token) = token.as_deref() {
                request = request.header("PRIVATE-TOKEN", token);
            }
            match request.send() {
                Ok(resp) if resp.status().is_success() => {
                    ok = true;
                    html_url = Some(mr.url.clone());
                }
                Ok(resp) => {
                    error = Some(format!("GitLab fallback note {}", resp.status()));
                }
                Err(e) => error = Some(e.to_string()),
            }
        }
        results.push(HostedCommentResult {
            local_id: comment.id,
            path: comment.path,
            line: comment.line,
            side: comment.side,
            ok,
            url: html_url,
            error,
        });
    }
    let posted = results.iter().filter(|r| r.ok).count();
    let failed = results.len() - posted;
    Ok(HostedReviewResult {
        provider: "gitlab".to_string(),
        pr_number: mr.number,
        pr_url: mr.url,
        posted,
        failed,
        comments: results,
    })
}

#[cfg(test)]
mod review_tests {
    use super::*;

    fn comment() -> HostedReviewComment {
        HostedReviewComment {
            id: "rc-1".to_string(),
            path: "src/lib.rs".to_string(),
            line: 42,
            side: "new".to_string(),
            body: "Please simplify this.".to_string(),
        }
    }

    #[test]
    fn github_inline_payload_uses_the_pr_head_and_right_side() {
        let payload = github_review_comment_payload(&comment(), "abc123");
        assert_eq!(payload["commit_id"], "abc123");
        assert_eq!(payload["path"], "src/lib.rs");
        assert_eq!(payload["line"], 42);
        assert_eq!(payload["side"], "RIGHT");
    }

    #[test]
    fn github_old_side_uses_left() {
        let mut c = comment();
        c.side = "old".to_string();
        let payload = github_review_comment_payload(&c, "abc123");
        assert_eq!(payload["side"], "LEFT");
    }

    #[test]
    fn gitlab_position_puts_the_line_on_the_correct_side() {
        let c = comment();
        let payload = gitlab_position_payload(&c, "base", "head", "start");
        assert_eq!(payload["new_line"], 42);
        assert!(payload.get("old_line").is_none());

        let mut old = c;
        old.side = "old".to_string();
        let payload = gitlab_position_payload(&old, "base", "head", "start");
        assert_eq!(payload["old_line"], 42);
        assert!(payload.get("new_line").is_none());
    }
}
