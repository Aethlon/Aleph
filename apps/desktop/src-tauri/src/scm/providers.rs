//! Provider-agnostic hosting provider interface & implementations for GitHub
//! and Vanta Origin.
//!
//! All PR operations go through [`ScmHostingProvider`] so UI components and
//! the unified multi-repository PR inbox remain completely decoupled from
//! provider wire formats. Local Git works with zero authentication; provider
//! endpoints attach tokens only from [`crate::scm::credentials`] in backend memory.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use haru_host::async_trait;
use lazy_static::lazy_static;
use parking_lot::Mutex;
use rusqlite::params;
use serde_json::{json, Value};

use crate::scm::credentials::{
    default_base_url, resolve_auth_for_host, save_connection, ResolvedProviderAuth,
};
use crate::scm::types::{
    ScmAuthKind, ScmCommentInput, ScmCreatePrInput, ScmMergePrInput, ScmOAuthDeviceStart,
    ScmPrChangedFile, ScmPrCheck, ScmPrComment, ScmPrCommit, ScmPrReview, ScmProviderConnection,
    ScmProviderKind, ScmPullRequestDetail, ScmPullRequestSummary, ScmRepository, ScmReviewInput,
};

#[derive(Clone, Debug)]
pub struct RepoRemoteContext {
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: String,
    pub provider: ScmProviderKind,
    pub host: String,
    pub base_url: String,
    pub owner: String,
    pub repo: String,
    pub web_base_url: String,
}

#[async_trait]
pub trait ScmHostingProvider: Send + Sync {
    async fn verify_token(&self, base_url: &str, token: &str) -> Result<String, String>;

    async fn list_prs(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        state: &str,
    ) -> Result<Vec<ScmPullRequestSummary>, String>;

    async fn get_pr_detail(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        number: u64,
    ) -> Result<ScmPullRequestDetail, String>;

    async fn create_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCreatePrInput,
    ) -> Result<ScmPullRequestSummary, String>;

    async fn submit_review(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmReviewInput,
    ) -> Result<(), String>;

    async fn post_comment(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCommentInput,
    ) -> Result<(), String>;

    async fn merge_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmMergePrInput,
    ) -> Result<(), String>;
}

// ── GitHub Provider ───────────────────────────────────────────────────────────

pub struct GitHubProvider;

const GITHUB_PER_PAGE: usize = 100;
const GITHUB_MAX_PAGES: usize = 100;

fn github_pr_is_merged(pr: &Value) -> bool {
    pr.get("merged").and_then(Value::as_bool) == Some(true)
        || pr
            .get("merged_at")
            .and_then(Value::as_str)
            .is_some_and(|ts| !ts.trim().is_empty())
}

fn github_pr_state(pr: &Value) -> String {
    if github_pr_is_merged(pr) {
        "merged".to_string()
    } else {
        pr.get("state")
            .and_then(Value::as_str)
            .unwrap_or("open")
            .to_ascii_lowercase()
    }
}

/// GitHub only accepts `open`, `closed` or `all` for the pulls `state` query.
/// HARU's contract distinguishes merged from closed, so map a merged filter to
/// GitHub's closed list and filter client-side.
fn github_list_state_filter(state: &str) -> (String, bool) {
    match state.trim().to_ascii_lowercase().as_str() {
        "merged" => ("closed".to_string(), true),
        "closed" => ("closed".to_string(), false),
        "all" => ("all".to_string(), false),
        "open" | "" => ("open".to_string(), false),
        other => (other.to_string(), false),
    }
}

fn parse_github_next_link(header: &str) -> Option<String> {
    let mut cursor = 0usize;
    while cursor < header.len() {
        let start = header[cursor..].find('<')? + cursor;
        let end = header[start + 1..].find('>')? + start + 1;
        let url = header[start + 1..end].trim();
        let after = &header[end + 1..];
        let params_end = after.find(',').unwrap_or(after.len());
        let params = &after[..params_end];
        let is_next = params.split(';').any(|param| {
            let param = param.trim();
            param
                .strip_prefix("rel=")
                .map(|rel| {
                    rel.trim()
                        .trim_matches('"')
                        .split_whitespace()
                        .any(|part| part.eq_ignore_ascii_case("next"))
                })
                .unwrap_or(false)
        });
        if is_next && !url.is_empty() {
            return Some(url.to_string());
        }
        if params_end == after.len() {
            break;
        }
        cursor = end + 1 + params_end + 1;
    }
    None
}

fn github_next_link(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let value = headers.get(reqwest::header::LINK)?.to_str().ok()?;
    parse_github_next_link(value)
}

/// Record a GitHub user object's `login -> avatar_url`, keyed by the
/// lowercased login so UI lookups match regardless of casing. App bot logins
/// such as `dependabot[bot]` are kept verbatim (lowercased only).
fn record_github_avatar(map: &mut BTreeMap<String, String>, user: &Value) {
    if user["type"].as_str() == Some("Team") {
        return;
    }
    let Some(login) = user["login"]
        .as_str()
        .map(str::trim)
        .filter(|login| !login.is_empty() && !login.contains('/'))
    else {
        return;
    };
    let Some(avatar_url) = user["avatar_url"]
        .as_str()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    else {
        return;
    };
    map.entry(login.to_ascii_lowercase())
        .or_insert_with(|| avatar_url.to_string());
}

fn github_resolve_next_url(
    base_url: &str,
    current_url: &str,
    next: &str,
) -> Result<String, String> {
    let base =
        reqwest::Url::parse(base_url).map_err(|e| format!("invalid GitHub base URL: {e}"))?;
    let current = reqwest::Url::parse(current_url).unwrap_or_else(|_| base.clone());
    let next_url = current
        .join(next.trim())
        .map_err(|e| format!("invalid next-page link from GitHub: {e}"))?;
    if !matches!(next_url.scheme(), "http" | "https") {
        return Err(
            "GitHub returned a non-HTTP pagination link; refusing to follow it".to_string(),
        );
    }
    if next_url.scheme() != base.scheme()
        || next_url.host_str() != base.host_str()
        || next_url.port_or_known_default() != base.port_or_known_default()
    {
        return Err(
            "GitHub returned a cross-origin pagination link; refusing to follow it".to_string(),
        );
    }
    if !next_url.username().is_empty() || next_url.password().is_some() {
        return Err(
            "GitHub returned a pagination link with embedded credentials; refusing to follow it"
                .to_string(),
        );
    }
    Ok(next_url.to_string())
}

fn redact_github_secrets(input: &str, token: Option<&str>) -> String {
    let mut text = input.to_string();
    if let Some(token) = token.map(str::trim).filter(|t| !t.is_empty()) {
        text = text.replace(token, "[REDACTED]");
    }
    for prefix in ["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        loop {
            let Some(start) = text.find(prefix) else {
                break;
            };
            let tail_start = start + prefix.len();
            let tail_len = text[tail_start..]
                .char_indices()
                .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap_or(0);
            text.replace_range(start..tail_start + tail_len, "[REDACTED]");
        }
    }
    text
}

fn truncate_github_error_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn github_error_body_summary(body: &str, token: Option<&str>) -> String {
    let raw = body.trim();
    if raw.is_empty() {
        return String::new();
    }
    let extracted = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| {
            let message = value.get("message").and_then(Value::as_str)?.trim();
            if message.is_empty() {
                return None;
            }
            let mut out = message.to_string();
            if let Some(errors) = value.get("errors").and_then(Value::as_array) {
                let details: Vec<String> = errors
                    .iter()
                    .take(3)
                    .filter_map(|error| {
                        if let Some(text) = error.as_str() {
                            return Some(text.to_string());
                        }
                        let field = error.get("field").and_then(Value::as_str);
                        let code = error.get("code").and_then(Value::as_str);
                        let message = error.get("message").and_then(Value::as_str);
                        match (field, code, message) {
                            (Some(field), Some(code), _) => Some(format!("{field}: {code}")),
                            (_, _, Some(message)) => Some(message.to_string()),
                            (Some(field), None, None) => Some(field.to_string()),
                            _ => None,
                        }
                    })
                    .collect();
                if !details.is_empty() {
                    out.push_str(": ");
                    out.push_str(&details.join("; "));
                }
            }
            Some(out)
        })
        .unwrap_or_else(|| raw.to_string());
    let cleaned = extracted.replace('\r', " ").replace('\n', " ");
    let redacted = redact_github_secrets(cleaned.trim(), token);
    truncate_github_error_text(&redacted, 300)
}

fn github_api_error(
    context: &str,
    status: reqwest::StatusCode,
    body: &str,
    token: Option<&str>,
) -> String {
    let detail = github_error_body_summary(body, token);
    if detail.is_empty() {
        format!("{context} ({status})")
    } else {
        format!("{context} ({status}): {detail}")
    }
}

fn github_transport_error(context: &str, error: reqwest::Error, token: Option<&str>) -> String {
    let detail = redact_github_secrets(&error.without_url().to_string(), token);
    format!("{context}: {detail}")
}

impl GitHubProvider {
    async fn get_pages(
        client: &reqwest::Client,
        auth: &ResolvedProviderAuth,
        base_url: &str,
        initial_url: String,
        context: &str,
    ) -> Result<Vec<Value>, String> {
        let token = auth.token.as_ref().map(|t| t.expose());
        let mut pages = Vec::new();
        let mut next_url = Some(initial_url);
        let mut seen = std::collections::HashSet::new();
        while let Some(url) = next_url.take() {
            if pages.len() >= GITHUB_MAX_PAGES {
                return Err(format!(
                    "{context}: GitHub pagination exceeded {GITHUB_MAX_PAGES} pages"
                ));
            }
            if !seen.insert(url.clone()) {
                return Err(format!(
                    "{context}: GitHub pagination repeated the same page URL"
                ));
            }
            let resp = Self::apply_headers(client.get(&url), Some(auth))
                .send()
                .await
                .map_err(|e| github_transport_error(context, e, token))?;
            let status = resp.status();
            if !status.is_success() {
                let body = resp.text().await.unwrap_or_default();
                return Err(github_api_error(context, status, &body, token));
            }
            let link_next = github_next_link(resp.headers());
            let page = resp
                .json::<Value>()
                .await
                .map_err(|e| format!("{context}: GitHub returned invalid JSON: {e}"))?;
            pages.push(page);
            if let Some(next) = link_next {
                let resolved = github_resolve_next_url(base_url, &url, &next)
                    .map_err(|e| format!("{context}: {e}"))?;
                next_url = Some(resolved);
            }
        }
        Ok(pages)
    }

    async fn get_paginated_array(
        client: &reqwest::Client,
        auth: &ResolvedProviderAuth,
        base_url: &str,
        initial_url: String,
        context: &str,
    ) -> Result<Vec<Value>, String> {
        let pages = Self::get_pages(client, auth, base_url, initial_url, context).await?;
        let mut items = Vec::new();
        for page in pages {
            match page {
                Value::Array(arr) => items.extend(arr),
                _ => return Err(format!("{context}: GitHub returned a non-array page")),
            }
        }
        Ok(items)
    }

    fn client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .user_agent("HARU-SCM/1.0")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {e}"))
    }

    fn apply_headers(
        req: reqwest::RequestBuilder,
        auth: Option<&ResolvedProviderAuth>,
    ) -> reqwest::RequestBuilder {
        let mut r = req
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(a) = auth {
            if let Some(ref token) = a.token {
                r = r.header("Authorization", format!("Bearer {}", token.expose()));
            }
        }
        r
    }
}

#[async_trait]
impl ScmHostingProvider for GitHubProvider {
    async fn verify_token(&self, base_url: &str, token: &str) -> Result<String, String> {
        let client = Self::client()?;
        let url = format!("{}/user", base_url.trim_end_matches('/'));
        let resp = client
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| github_transport_error("GitHub connection error", e, Some(token)))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "GitHub authentication failed",
                status,
                &body,
                Some(token),
            ));
        }
        let body: Value = resp.json().await.map_err(|e| {
            format!("GitHub authentication failed: GitHub returned invalid JSON: {e}")
        })?;
        Ok(body["login"].as_str().unwrap_or("github-user").to_string())
    }

    async fn list_prs(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        state: &str,
    ) -> Result<Vec<ScmPullRequestSummary>, String> {
        let client = Self::client()?;
        let (api_state, merged_only) = github_list_state_filter(state);
        let url = format!(
            "{}/repos/{}/{}/pulls?state={}&per_page={GITHUB_PER_PAGE}",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            urlencoding::encode(&api_state)
        );
        let items = Self::get_paginated_array(
            &client,
            auth,
            &ctx.base_url,
            url,
            "GitHub PR list request failed",
        )
        .await?;
        let current_login = auth
            .connection
            .as_ref()
            .and_then(|c| c.account.as_deref())
            .map(|s| s.to_ascii_lowercase());

        let mut prs = Vec::with_capacity(items.len());
        for pr in items {
            if merged_only && !github_pr_is_merged(&pr) {
                continue;
            }
            let number = pr["number"].as_u64().unwrap_or(0);
            let author = pr["user"]["login"]
                .as_str()
                .unwrap_or("unknown")
                .to_string();
            let draft = pr["draft"].as_bool().unwrap_or(false);
            let requested = pr["requested_reviewers"]
                .as_array()
                .map(|arr| {
                    arr.iter().any(|u| {
                        current_login.as_deref().is_some_and(|me| {
                            u["login"].as_str().unwrap_or("").eq_ignore_ascii_case(me)
                        })
                    })
                })
                .unwrap_or(false);
            let authored_by_me = current_login
                .as_deref()
                .is_some_and(|me| author.eq_ignore_ascii_case(me));

            let pr_state = github_pr_state(&pr);

            let head_sha = pr["head"]["sha"].as_str().map(str::to_string);
            let mut ci_status = "none".to_string();
            if let Some(ref sha) = head_sha {
                if let Ok(checks) = self.fetch_check_runs(&client, ctx, auth, sha).await {
                    ci_status = summarize_checks(&checks);
                }
            }

            prs.push(ScmPullRequestSummary {
                id: format!("gh:{}/{}:{}", ctx.owner, ctx.repo, number),
                repo_id: ctx.repo_id.clone(),
                repo_name: ctx.repo_name.clone(),
                repo_path: ctx.repo_path.clone(),
                provider: ScmProviderKind::Github,
                number,
                title: pr["title"].as_str().unwrap_or("").to_string(),
                url: pr["html_url"].as_str().unwrap_or("").to_string(),
                author,
                state: pr_state,
                draft,
                review_requested: requested,
                authored_by_me,
                review_decision: if requested {
                    "review_required".to_string()
                } else {
                    "none".to_string()
                },
                ci_status,
                mergeable: pr["mergeable"].as_bool(),
                has_conflicts: pr["mergeable"].as_bool() == Some(false),
                head_branch: pr["head"]["ref"].as_str().unwrap_or("").to_string(),
                base_branch: pr["base"]["ref"].as_str().unwrap_or("").to_string(),
                head_sha,
                created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
                updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
                additions: pr["additions"].as_u64().unwrap_or(0) as u32,
                deletions: pr["deletions"].as_u64().unwrap_or(0) as u32,
                changed_files_count: pr["changed_files"].as_u64().unwrap_or(0) as u32,
            });
        }

        Ok(prs)
    }

    async fn get_pr_detail(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        number: u64,
    ) -> Result<ScmPullRequestDetail, String> {
        let client = Self::client()?;
        let token = auth.token.as_ref().map(|t| t.expose());
        let base = ctx.base_url.trim_end_matches('/');
        let pr_url = format!("{base}/repos/{}/{}/pulls/{number}", ctx.owner, ctx.repo);
        let resp = Self::apply_headers(client.get(&pr_url), Some(auth))
            .send()
            .await
            .map_err(|e| github_transport_error("GitHub PR fetch failed", e, token))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "GitHub PR fetch failed",
                status,
                &body,
                token,
            ));
        }
        let pr: Value = resp
            .json()
            .await
            .map_err(|e| format!("GitHub PR fetch failed: GitHub returned invalid JSON: {e}"))?;

        // Parallel paginated sub-requests for files, reviews, review comments,
        // issue comments and commits. Failures are surfaced, not silently
        // converted into empty collections.
        let files_url = format!("{pr_url}/files?per_page={GITHUB_PER_PAGE}");
        let reviews_url = format!("{pr_url}/reviews?per_page={GITHUB_PER_PAGE}");
        let rcomments_url = format!("{pr_url}/comments?per_page={GITHUB_PER_PAGE}");
        let icomments_url = format!(
            "{base}/repos/{}/{}/issues/{number}/comments?per_page={GITHUB_PER_PAGE}",
            ctx.owner, ctx.repo
        );
        let commits_url = format!("{pr_url}/commits?per_page={GITHUB_PER_PAGE}");

        let (files_arr, reviews_arr, rcomments_arr, icomments_arr, commits_arr) = tokio::try_join!(
            Self::get_paginated_array(
                &client,
                auth,
                &ctx.base_url,
                files_url,
                "GitHub PR files request failed",
            ),
            Self::get_paginated_array(
                &client,
                auth,
                &ctx.base_url,
                reviews_url,
                "GitHub PR reviews request failed",
            ),
            Self::get_paginated_array(
                &client,
                auth,
                &ctx.base_url,
                rcomments_url,
                "GitHub PR review comments request failed",
            ),
            Self::get_paginated_array(
                &client,
                auth,
                &ctx.base_url,
                icomments_url,
                "GitHub PR issue comments request failed",
            ),
            Self::get_paginated_array(
                &client,
                auth,
                &ctx.base_url,
                commits_url,
                "GitHub PR commits request failed",
            ),
        )?;

        let mut files = Vec::new();
        for f in files_arr {
            files.push(ScmPrChangedFile {
                path: f["filename"].as_str().unwrap_or("").to_string(),
                previous_path: f["previous_filename"].as_str().map(str::to_string),
                status: f["status"].as_str().unwrap_or("modified").to_string(),
                additions: f["additions"].as_u64().unwrap_or(0) as u32,
                deletions: f["deletions"].as_u64().unwrap_or(0) as u32,
                patch: f["patch"].as_str().unwrap_or("").to_string(),
            });
        }

        let mut avatar_urls = BTreeMap::new();
        record_github_avatar(&mut avatar_urls, &pr["user"]);

        let mut reviews = Vec::new();
        for rv in reviews_arr {
            record_github_avatar(&mut avatar_urls, &rv["user"]);
            let st = rv["state"]
                .as_str()
                .unwrap_or("COMMENTED")
                .to_ascii_lowercase();
            reviews.push(ScmPrReview {
                id: rv["id"].as_u64().unwrap_or(0).to_string(),
                author: rv["user"]["login"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
                state: st,
                body: rv["body"].as_str().unwrap_or("").to_string(),
                submitted_at: rv["submitted_at"].as_str().unwrap_or("").to_string(),
                commit_sha: rv["commit_id"].as_str().map(str::to_string),
            });
        }

        let mut comments = Vec::new();
        for c in icomments_arr {
            record_github_avatar(&mut avatar_urls, &c["user"]);
            comments.push(ScmPrComment {
                id: format!("ic-{}", c["id"].as_u64().unwrap_or(0)),
                author: c["user"]["login"].as_str().unwrap_or("unknown").to_string(),
                body: c["body"].as_str().unwrap_or("").to_string(),
                path: None,
                line: None,
                side: None,
                created_at: c["created_at"].as_str().unwrap_or("").to_string(),
                resolved: false,
            });
        }
        for c in rcomments_arr {
            record_github_avatar(&mut avatar_urls, &c["user"]);
            comments.push(ScmPrComment {
                id: format!("rc-{}", c["id"].as_u64().unwrap_or(0)),
                author: c["user"]["login"].as_str().unwrap_or("unknown").to_string(),
                body: c["body"].as_str().unwrap_or("").to_string(),
                path: c["path"].as_str().map(str::to_string),
                line: c["line"]
                    .as_u64()
                    .or_else(|| c["original_line"].as_u64())
                    .map(|n| n as u32),
                side: c["side"].as_str().map(str::to_string),
                created_at: c["created_at"].as_str().unwrap_or("").to_string(),
                resolved: false,
            });
        }

        let mut commits = Vec::new();
        for c in commits_arr {
            let sha = c["sha"].as_str().unwrap_or("").to_string();
            if sha.is_empty() {
                continue;
            }
            let short_sha: String = sha.chars().take(7).collect();
            let timestamp = c["commit"]["author"]["date"]
                .as_str()
                .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                .map(|d| d.timestamp())
                .unwrap_or(0);
            let message = c["commit"]["message"].as_str().unwrap_or("");
            commits.push(ScmPrCommit {
                sha,
                short_sha,
                summary: message.lines().next().unwrap_or("").to_string(),
                author: c["commit"]["author"]["name"]
                    .as_str()
                    .or_else(|| c["author"]["login"].as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                author_email: c["commit"]["author"]["email"]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
                timestamp,
                relative_time: crate::scm::ops::relative_time(timestamp),
            });
        }

        let labels = pr["labels"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|l| l["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let requested_reviewers = pr["requested_reviewers"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| {
                        record_github_avatar(&mut avatar_urls, u);
                        u["login"]
                            .as_str()
                            .or_else(|| u["slug"].as_str())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let assignees = pr["assignees"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|u| {
                        record_github_avatar(&mut avatar_urls, u);
                        u["login"].as_str().map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let merged_at = pr["merged_at"].as_str().map(str::to_string);

        let head_sha = pr["head"]["sha"].as_str().map(str::to_string);
        let checks = if let Some(ref sha) = head_sha {
            self.fetch_check_runs(&client, ctx, auth, sha).await?
        } else {
            vec![]
        };

        let review_decision = derive_review_decision(&reviews);
        let current_login = auth
            .connection
            .as_ref()
            .and_then(|c| c.account.as_deref())
            .map(|s| s.to_ascii_lowercase());
        let author = pr["user"]["login"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let requested = pr["requested_reviewers"]
            .as_array()
            .map(|arr| {
                arr.iter().any(|u| {
                    current_login.as_deref().is_some_and(|me| {
                        u["login"].as_str().unwrap_or("").eq_ignore_ascii_case(me)
                    })
                })
            })
            .unwrap_or(false);

        let summary = ScmPullRequestSummary {
            id: format!("gh:{}/{}:{}", ctx.owner, ctx.repo, number),
            repo_id: ctx.repo_id.clone(),
            repo_name: ctx.repo_name.clone(),
            repo_path: ctx.repo_path.clone(),
            provider: ScmProviderKind::Github,
            number,
            title: pr["title"].as_str().unwrap_or("").to_string(),
            url: pr["html_url"].as_str().unwrap_or("").to_string(),
            author: author.clone(),
            state: github_pr_state(&pr),
            draft: pr["draft"].as_bool().unwrap_or(false),
            review_requested: requested,
            authored_by_me: current_login
                .as_deref()
                .is_some_and(|me| author.eq_ignore_ascii_case(me)),
            review_decision,
            ci_status: summarize_checks(&checks),
            mergeable: pr["mergeable"].as_bool(),
            has_conflicts: pr["mergeable"].as_bool() == Some(false)
                || pr["mergeable_state"].as_str() == Some("dirty"),
            head_branch: pr["head"]["ref"].as_str().unwrap_or("").to_string(),
            base_branch: pr["base"]["ref"].as_str().unwrap_or("").to_string(),
            head_sha,
            created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
            updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
            additions: pr["additions"].as_u64().unwrap_or(0) as u32,
            deletions: pr["deletions"].as_u64().unwrap_or(0) as u32,
            changed_files_count: files.len() as u32,
        };

        Ok(ScmPullRequestDetail {
            summary,
            body: pr["body"].as_str().unwrap_or("").to_string(),
            files,
            reviews,
            comments,
            checks,
            labels,
            requested_reviewers,
            assignees,
            commits,
            merged_at,
            avatar_urls,
        })
    }

    async fn create_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCreatePrInput,
    ) -> Result<ScmPullRequestSummary, String> {
        if auth.token.is_none() {
            return Err(
                "Connect a GitHub account in Settings -> Source Control to create pull requests."
                    .to_string(),
            );
        }
        let client = Self::client()?;
        let token = auth.token.as_ref().map(|t| t.expose());
        let url = format!(
            "{}/repos/{}/{}/pulls",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo
        );
        let resp = Self::apply_headers(client.post(&url), Some(auth))
            .json(&json!({
                "title": input.title,
                "body": input.body,
                "head": input.head_branch,
                "base": input.base_branch,
                "draft": input.draft,
            }))
            .send()
            .await
            .map_err(|e| github_transport_error("Failed to create GitHub PR", e, token))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "Failed to create GitHub PR",
                status,
                &body,
                token,
            ));
        }
        let pr: Value = resp.json().await.map_err(|e| {
            format!("Failed to create GitHub PR: GitHub returned invalid JSON: {e}")
        })?;
        let number = pr["number"].as_u64().unwrap_or(0);
        Ok(ScmPullRequestSummary {
            id: format!("gh:{}/{}:{}", ctx.owner, ctx.repo, number),
            repo_id: ctx.repo_id.clone(),
            repo_name: ctx.repo_name.clone(),
            repo_path: ctx.repo_path.clone(),
            provider: ScmProviderKind::Github,
            number,
            title: pr["title"].as_str().unwrap_or(&input.title).to_string(),
            url: pr["html_url"].as_str().unwrap_or("").to_string(),
            author: pr["user"]["login"].as_str().unwrap_or("").to_string(),
            state: pr["state"].as_str().unwrap_or("open").to_string(),
            draft: pr["draft"].as_bool().unwrap_or(input.draft),
            review_requested: false,
            authored_by_me: true,
            review_decision: "none".to_string(),
            ci_status: "none".to_string(),
            mergeable: pr["mergeable"].as_bool(),
            has_conflicts: false,
            head_branch: input.head_branch.clone(),
            base_branch: input.base_branch.clone(),
            head_sha: pr["head"]["sha"].as_str().map(str::to_string),
            created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
            updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
            additions: 0,
            deletions: 0,
            changed_files_count: 0,
        })
    }

    async fn submit_review(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmReviewInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect a GitHub account in Settings -> Source Control to submit reviews."
                    .to_string(),
            );
        }
        let event = match input.state.as_str() {
            "approve" | "approved" => "APPROVE",
            "request_changes" | "changes_requested" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        let client = Self::client()?;
        let token = auth.token.as_ref().map(|t| t.expose());
        let url = format!(
            "{}/repos/{}/{}/pulls/{}/reviews",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            input.number
        );
        let resp = Self::apply_headers(client.post(&url), Some(auth))
            .json(&json!({ "event": event, "body": input.body }))
            .send()
            .await
            .map_err(|e| github_transport_error("GitHub review failed", e, token))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "GitHub review failed",
                status,
                &body,
                token,
            ));
        }
        Ok(())
    }

    async fn post_comment(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCommentInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect a GitHub account in Settings -> Source Control to post comments."
                    .to_string(),
            );
        }
        let client = Self::client()?;
        let token = auth.token.as_ref().map(|t| t.expose());
        let base = ctx.base_url.trim_end_matches('/');
        let (url, body_json) = if let (Some(ref path), Some(line)) = (&input.path, input.line) {
            let sha = input
                .commit_sha
                .as_deref()
                .ok_or_else(|| "Inline comment requires head commit SHA.".to_string())?;
            (
                format!(
                    "{base}/repos/{}/{}/pulls/{}/comments",
                    ctx.owner, ctx.repo, input.number
                ),
                json!({
                    "body": input.body,
                    "commit_id": sha,
                    "path": path,
                    "line": line,
                    "side": input.side.as_deref().unwrap_or("RIGHT"),
                }),
            )
        } else {
            (
                format!(
                    "{base}/repos/{}/{}/issues/{}/comments",
                    ctx.owner, ctx.repo, input.number
                ),
                json!({ "body": input.body }),
            )
        };
        let resp = Self::apply_headers(client.post(&url), Some(auth))
            .json(&body_json)
            .send()
            .await
            .map_err(|e| github_transport_error("GitHub comment failed", e, token))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "GitHub comment failed",
                status,
                &body,
                token,
            ));
        }
        Ok(())
    }

    async fn merge_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmMergePrInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect a GitHub account in Settings -> Source Control to merge PRs.".to_string(),
            );
        }
        let method = match input.strategy.as_str() {
            "squash" | "rebase" => input.strategy.as_str(),
            _ => "merge",
        };
        let client = Self::client()?;
        let token = auth.token.as_ref().map(|t| t.expose());
        let url = format!(
            "{}/repos/{}/{}/pulls/{}/merge",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            input.number
        );
        let mut payload = json!({ "merge_method": method });
        if let Some(ref msg) = input.commit_message {
            if !msg.trim().is_empty() {
                payload["commit_title"] = json!(msg.trim());
            }
        }
        let resp = Self::apply_headers(client.put(&url), Some(auth))
            .json(&payload)
            .send()
            .await
            .map_err(|e| github_transport_error("GitHub merge failed", e, token))?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(github_api_error(
                "GitHub merge failed",
                status,
                &body,
                token,
            ));
        }
        Ok(())
    }
}

impl GitHubProvider {
    async fn fetch_check_runs(
        &self,
        client: &reqwest::Client,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        sha: &str,
    ) -> Result<Vec<ScmPrCheck>, String> {
        let url = format!(
            "{}/repos/{}/{}/commits/{sha}/check-runs?per_page={GITHUB_PER_PAGE}",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo
        );
        let pages = Self::get_pages(
            client,
            auth,
            &ctx.base_url,
            url,
            "GitHub check runs request failed",
        )
        .await?;
        let mut checks = Vec::new();
        for page in pages {
            let Some(arr) = page.get("check_runs").and_then(Value::as_array) else {
                return Err(
                    "GitHub check runs request failed: GitHub returned a response without check_runs"
                        .to_string(),
                );
            };
            for c in arr {
                let status = c["status"].as_str().unwrap_or("completed").to_string();
                let conclusion = c["conclusion"]
                    .as_str()
                    .unwrap_or(if status == "completed" {
                        "neutral"
                    } else {
                        "pending"
                    })
                    .to_string();
                checks.push(ScmPrCheck {
                    name: c["name"].as_str().unwrap_or("check").to_string(),
                    status,
                    conclusion,
                    details_url: c["html_url"].as_str().map(str::to_string),
                    description: c["output"]["title"].as_str().map(str::to_string),
                });
            }
        }
        Ok(checks)
    }
}

// ── Vanta Origin Provider ─────────────────────────────────────────────────────

pub struct OriginProvider;

impl OriginProvider {
    fn client() -> Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .user_agent("HARU-SCM/1.0")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {e}"))
    }

    fn apply_auth(
        req: reqwest::RequestBuilder,
        auth: Option<&ResolvedProviderAuth>,
    ) -> reqwest::RequestBuilder {
        if let Some(a) = auth {
            if let Some(ref token) = a.token {
                return req.header("Authorization", format!("Bearer {}", token.expose()));
            }
        }
        req
    }
}

#[async_trait]
impl ScmHostingProvider for OriginProvider {
    async fn verify_token(&self, base_url: &str, token: &str) -> Result<String, String> {
        let client = Self::client()?;
        let url = format!("{}/api/v1/auth/me", base_url.trim_end_matches('/'));
        let resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .map_err(|e| format!("Origin connection error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Origin authentication failed ({})", resp.status()));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let user = &body["user"];
        let login = user["login"]
            .as_str()
            .or_else(|| body["login"].as_str())
            .unwrap_or("origin-user");
        Ok(login.to_string())
    }

    async fn list_prs(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        state: &str,
    ) -> Result<Vec<ScmPullRequestSummary>, String> {
        let client = Self::client()?;
        let url = format!(
            "{}/api/v1/repos/{}/{}/pulls{}",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            if state == "all" {
                "".to_string()
            } else {
                format!("?state={}", urlencoding::encode(state))
            }
        );
        let resp = Self::apply_auth(client.get(&url), Some(auth))
            .send()
            .await
            .map_err(|e| format!("Origin PR list error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "Origin API error ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let arr = body["pull_requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut prs = Vec::with_capacity(arr.len());
        for pr in arr {
            let number = pr["number"].as_u64().unwrap_or(0);
            let pr_url = format!(
                "{}/{}/{}/pulls/{number}",
                ctx.web_base_url.trim_end_matches('/'),
                ctx.owner,
                ctx.repo
            );
            let draft = pr["is_draft"].as_i64().unwrap_or(0) != 0
                || pr["is_draft"].as_bool().unwrap_or(false);
            let author = pr["author_login"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("user#{}", pr["author_id"].as_i64().unwrap_or(0)));
            prs.push(ScmPullRequestSummary {
                id: format!("origin:{}/{}:{}", ctx.owner, ctx.repo, number),
                repo_id: ctx.repo_id.clone(),
                repo_name: ctx.repo_name.clone(),
                repo_path: ctx.repo_path.clone(),
                provider: ScmProviderKind::Origin,
                number,
                title: pr["title"].as_str().unwrap_or("").to_string(),
                url: pr_url,
                author,
                state: pr["state"].as_str().unwrap_or("open").to_string(),
                draft,
                review_requested: false,
                authored_by_me: false,
                review_decision: "none".to_string(),
                ci_status: "none".to_string(),
                mergeable: None,
                has_conflicts: false,
                head_branch: pr["source_branch"].as_str().unwrap_or("").to_string(),
                base_branch: pr["target_branch"].as_str().unwrap_or("").to_string(),
                head_sha: pr["head_commit_oid"].as_str().map(str::to_string),
                created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
                updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
                additions: 0,
                deletions: 0,
                changed_files_count: 0,
            });
        }
        Ok(prs)
    }

    async fn get_pr_detail(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        number: u64,
    ) -> Result<ScmPullRequestDetail, String> {
        let client = Self::client()?;
        let base = ctx.base_url.trim_end_matches('/');
        let pr_url = format!(
            "{base}/api/v1/repos/{}/{}/pulls/{number}",
            ctx.owner, ctx.repo
        );
        let diff_url = format!("{pr_url}/diff/structured");

        let (pr_res, diff_res) = tokio::join!(
            Self::apply_auth(client.get(&pr_url), Some(auth)).send(),
            Self::apply_auth(client.get(&diff_url), Some(auth)).send(),
        );

        let resp = pr_res.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Origin PR fetch failed ({})", resp.status()));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let pr = &body["pull_request"];
        let mergeable = body["mergeable"].as_bool();
        let conflicts_empty = body["conflicts"]
            .as_array()
            .map(|a| a.is_empty())
            .unwrap_or(true);

        let reviews: Vec<ScmPrReview> = body["reviews"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|rv| ScmPrReview {
                        id: rv["id"].as_i64().unwrap_or(0).to_string(),
                        author: format!("user#{}", rv["author_id"].as_i64().unwrap_or(0)),
                        state: rv["state"].as_str().unwrap_or("commented").to_string(),
                        body: rv["body"].as_str().unwrap_or("").to_string(),
                        submitted_at: rv["created_at"].as_str().unwrap_or("").to_string(),
                        commit_sha: rv["commit_oid"].as_str().map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let comments: Vec<ScmPrComment> = body["comments"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|c| ScmPrComment {
                        id: c["id"].as_i64().unwrap_or(0).to_string(),
                        author: format!("user#{}", c["author_id"].as_i64().unwrap_or(0)),
                        body: c["body"].as_str().unwrap_or("").to_string(),
                        path: c["path"].as_str().map(str::to_string),
                        line: c["line"].as_u64().map(|n| n as u32),
                        side: c["side"].as_str().map(str::to_string),
                        created_at: c["created_at"].as_str().unwrap_or("").to_string(),
                        resolved: c["resolved"].as_i64().unwrap_or(0) != 0,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut files = Vec::new();
        let mut head_sha: Option<String> = None;
        let mut additions = 0u32;
        let mut deletions = 0u32;
        if let Ok(dr) = diff_res {
            if let Ok(djson) = dr.json::<Value>().await {
                head_sha = djson["head_commit_oid"].as_str().map(str::to_string);
                additions = djson["total_additions"].as_u64().unwrap_or(0) as u32;
                deletions = djson["total_deletions"].as_u64().unwrap_or(0) as u32;
                if let Some(arr) = djson["files"].as_array() {
                    for f in arr {
                        let patch = f["patch"]
                            .as_str()
                            .or_else(|| f["unified_diff"].as_str())
                            .unwrap_or("")
                            .to_string();
                        files.push(ScmPrChangedFile {
                            path: f["path"].as_str().unwrap_or("").to_string(),
                            previous_path: f["old_path"].as_str().map(str::to_string),
                            status: f["status"].as_str().unwrap_or("modified").to_string(),
                            additions: f["additions"].as_u64().unwrap_or(0) as u32,
                            deletions: f["deletions"].as_u64().unwrap_or(0) as u32,
                            patch,
                        });
                    }
                }
            }
        }

        let mut checks = Vec::new();
        let mut ci_status = "none".to_string();
        if let Some(ref oid) = head_sha {
            let status_url = format!(
                "{base}/api/v1/repos/{}/{}/statuses/{oid}",
                ctx.owner, ctx.repo
            );
            if let Ok(sr) = Self::apply_auth(client.get(&status_url), Some(auth))
                .send()
                .await
            {
                if let Ok(sj) = sr.json::<Value>().await {
                    ci_status = sj["state"].as_str().unwrap_or("none").to_string();
                    if let Some(arr) = sj["statuses"].as_array() {
                        for st in arr {
                            let state_str = st["state"].as_str().unwrap_or("pending").to_string();
                            checks.push(ScmPrCheck {
                                name: st["context"].as_str().unwrap_or("ci").to_string(),
                                status: if state_str == "pending" {
                                    "in_progress".to_string()
                                } else {
                                    "completed".to_string()
                                },
                                conclusion: state_str,
                                details_url: st["target_url"].as_str().map(str::to_string),
                                description: st["description"].as_str().map(str::to_string),
                            });
                        }
                    }
                }
            }
        }

        let web_url = format!(
            "{}/{}/{}/pulls/{number}",
            ctx.web_base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo
        );
        let draft = pr["is_draft"].as_i64().unwrap_or(0) != 0;

        let summary = ScmPullRequestSummary {
            id: format!("origin:{}/{}:{}", ctx.owner, ctx.repo, number),
            repo_id: ctx.repo_id.clone(),
            repo_name: ctx.repo_name.clone(),
            repo_path: ctx.repo_path.clone(),
            provider: ScmProviderKind::Origin,
            number,
            title: pr["title"].as_str().unwrap_or("").to_string(),
            url: web_url,
            author: format!("user#{}", pr["author_id"].as_i64().unwrap_or(0)),
            state: pr["state"].as_str().unwrap_or("open").to_string(),
            draft,
            review_requested: false,
            authored_by_me: false,
            review_decision: derive_review_decision(&reviews),
            ci_status,
            mergeable,
            has_conflicts: mergeable == Some(false) || !conflicts_empty,
            head_branch: pr["source_branch"].as_str().unwrap_or("").to_string(),
            base_branch: pr["target_branch"].as_str().unwrap_or("").to_string(),
            head_sha,
            created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
            updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
            additions,
            deletions,
            changed_files_count: files.len() as u32,
        };

        Ok(ScmPullRequestDetail {
            summary,
            body: pr["body"].as_str().unwrap_or("").to_string(),
            files,
            reviews,
            comments,
            checks,
            labels: vec![],
            requested_reviewers: vec![],
            assignees: vec![],
            commits: vec![],
            merged_at: None,
            avatar_urls: BTreeMap::new(),
        })
    }

    async fn create_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCreatePrInput,
    ) -> Result<ScmPullRequestSummary, String> {
        if auth.token.is_none() {
            return Err(
                "Connect Vanta Origin in Settings -> Source Control to create pull requests."
                    .to_string(),
            );
        }
        let client = Self::client()?;
        let url = format!(
            "{}/api/v1/repos/{}/{}/pulls",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo
        );
        let resp = Self::apply_auth(client.post(&url), Some(auth))
            .json(&json!({
                "title": input.title,
                "body": input.body,
                "source_branch": input.head_branch,
                "target_branch": input.base_branch,
                "is_draft": input.draft,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!(
                "Failed to create Origin PR ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        let body: Value = resp.json().await.map_err(|e| e.to_string())?;
        let pr = body.get("pull_request").unwrap_or(&body);
        let number = pr["number"].as_u64().unwrap_or(0);
        Ok(ScmPullRequestSummary {
            id: format!("origin:{}/{}:{}", ctx.owner, ctx.repo, number),
            repo_id: ctx.repo_id.clone(),
            repo_name: ctx.repo_name.clone(),
            repo_path: ctx.repo_path.clone(),
            provider: ScmProviderKind::Origin,
            number,
            title: pr["title"].as_str().unwrap_or(&input.title).to_string(),
            url: format!(
                "{}/{}/{}/pulls/{number}",
                ctx.web_base_url.trim_end_matches('/'),
                ctx.owner,
                ctx.repo
            ),
            author: auth
                .connection
                .as_ref()
                .and_then(|c| c.account.clone())
                .unwrap_or_else(|| "me".to_string()),
            state: "open".to_string(),
            draft: input.draft,
            review_requested: false,
            authored_by_me: true,
            review_decision: "none".to_string(),
            ci_status: "none".to_string(),
            mergeable: None,
            has_conflicts: false,
            head_branch: input.head_branch.clone(),
            base_branch: input.base_branch.clone(),
            head_sha: None,
            created_at: pr["created_at"].as_str().unwrap_or("").to_string(),
            updated_at: pr["updated_at"].as_str().unwrap_or("").to_string(),
            additions: 0,
            deletions: 0,
            changed_files_count: 0,
        })
    }

    async fn submit_review(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmReviewInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect Vanta Origin in Settings -> Source Control to submit reviews.".to_string(),
            );
        }
        let state = match input.state.as_str() {
            "approve" | "approved" => "approved",
            "request_changes" | "changes_requested" => "changes_requested",
            _ => "commented",
        };
        let client = Self::client()?;
        let url = format!(
            "{}/api/v1/repos/{}/{}/pulls/{}/reviews",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            input.number
        );
        let resp = Self::apply_auth(client.post(&url), Some(auth))
            .json(&json!({
                "commit_oid": "HEAD",
                "state": state,
                "body": input.body,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!(
                "Origin review failed ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        Ok(())
    }

    async fn post_comment(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmCommentInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect Vanta Origin in Settings -> Source Control to post comments.".to_string(),
            );
        }
        let client = Self::client()?;
        let base = ctx.base_url.trim_end_matches('/');
        let (url, payload) = if let (Some(ref path), Some(line)) = (&input.path, input.line) {
            (
                format!(
                    "{base}/api/v1/repos/{}/{}/pulls/{}/comments",
                    ctx.owner, ctx.repo, input.number
                ),
                json!({
                    "commit_oid": input.commit_sha.as_deref().unwrap_or("HEAD"),
                    "path": path,
                    "line": line as i64,
                    "body": input.body,
                    "side": input.side.as_deref().unwrap_or("RIGHT"),
                }),
            )
        } else {
            (
                format!(
                    "{base}/api/v1/repos/{}/{}/issues/{}/comments",
                    ctx.owner, ctx.repo, input.number
                ),
                json!({ "body": input.body }),
            )
        };
        let resp = Self::apply_auth(client.post(&url), Some(auth))
            .json(&payload)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!(
                "Origin comment failed ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        Ok(())
    }

    async fn merge_pr(
        &self,
        ctx: &RepoRemoteContext,
        auth: &ResolvedProviderAuth,
        input: &ScmMergePrInput,
    ) -> Result<(), String> {
        if auth.token.is_none() {
            return Err(
                "Connect Vanta Origin in Settings -> Source Control to merge PRs.".to_string(),
            );
        }
        let strategy = match input.strategy.as_str() {
            "squash" | "rebase" => input.strategy.as_str(),
            _ => "merge",
        };
        let client = Self::client()?;
        let url = format!(
            "{}/api/v1/repos/{}/{}/pulls/{}/merge",
            ctx.base_url.trim_end_matches('/'),
            ctx.owner,
            ctx.repo,
            input.number
        );
        let resp = Self::apply_auth(client.post(&url), Some(auth))
            .json(&json!({
                "strategy": strategy,
                "commit_message": input.commit_message,
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!(
                "Origin merge failed ({}): {}",
                resp.status(),
                resp.text().await.unwrap_or_default()
            ));
        }
        Ok(())
    }
}

fn summarize_checks(checks: &[ScmPrCheck]) -> String {
    if checks.is_empty() {
        return "none".to_string();
    }
    if checks.iter().any(|c| {
        c.conclusion == "failure" || c.conclusion == "error" || c.conclusion == "cancelled"
    }) {
        "failure".to_string()
    } else if checks
        .iter()
        .any(|c| c.status != "completed" || c.conclusion == "pending")
    {
        "pending".to_string()
    } else {
        "success".to_string()
    }
}

fn derive_review_decision(reviews: &[ScmPrReview]) -> String {
    if reviews.iter().any(|r| r.state == "changes_requested") {
        "changes_requested".to_string()
    } else if reviews.iter().any(|r| r.state == "approved") {
        "approved".to_string()
    } else {
        "review_required".to_string()
    }
}

pub fn provider_impl(kind: ScmProviderKind) -> Option<Arc<dyn ScmHostingProvider>> {
    match kind {
        ScmProviderKind::Github => Some(Arc::new(GitHubProvider)),
        ScmProviderKind::Origin => Some(Arc::new(OriginProvider)),
        _ => None,
    }
}

pub fn remote_context_for_repo(repo: &ScmRepository) -> Option<RepoRemoteContext> {
    let kind = repo.provider_kind?;
    let host = repo.provider_host.clone()?;
    let owner = repo.provider_owner.clone()?;
    let repo_name = repo.provider_repo.clone()?;
    let auth = resolve_auth_for_host(kind, &host);
    let base_url = auth
        .connection
        .as_ref()
        .map(|c| c.base_url.clone())
        .unwrap_or_else(|| default_base_url(kind, &host));
    let web_base_url = if base_url.contains("api.github.com") {
        "https://github.com".to_string()
    } else {
        base_url.trim_end_matches("/api/v3").to_string()
    };

    Some(RepoRemoteContext {
        repo_id: repo.id.clone(),
        repo_name: repo.name.clone(),
        repo_path: repo.path.clone(),
        provider: kind,
        host,
        base_url,
        owner,
        repo: repo_name,
        web_base_url,
    })
}

pub fn remote_context_for_path(repo_path: &str) -> Result<RepoRemoteContext, String> {
    let repos = crate::scm::registry::list_tracked_repositories()?;
    let (_, target_key) =
        crate::scm::registry::normalize_repo_path(std::path::Path::new(repo_path));
    let matched = repos
        .iter()
        .find(|r| {
            crate::scm::registry::normalize_repo_path(std::path::Path::new(&r.path)).1 == target_key
        })
        .ok_or_else(|| "Repository is not tracked in SCM.".to_string())?;
    remote_context_for_repo(matched).ok_or_else(|| {
        "Repository has no supported GitHub or Origin remote configured.".to_string()
    })
}

// ── PR Inbox SQLite Cache ─────────────────────────────────────────────────────

fn cache_prs(prs: &[ScmPullRequestSummary]) {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return;
    };
    let Ok(conn) = crate::db::get_global_db_connection(app) else {
        return;
    };
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scm_pr_cache (
            id TEXT PRIMARY KEY,
            repo_id TEXT NOT NULL,
            payload_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
         );",
    );
    let now = chrono::Utc::now().timestamp_millis();
    for pr in prs {
        if let Ok(json_str) = serde_json::to_string(pr) {
            let _ = conn.execute(
                "INSERT INTO scm_pr_cache (id, repo_id, payload_json, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                    repo_id = excluded.repo_id,
                    payload_json = excluded.payload_json,
                    updated_at_ms = excluded.updated_at_ms",
                params![pr.id, pr.repo_id, json_str, now],
            );
        }
    }
}

pub fn load_cached_prs(repo_ids: &[String]) -> Vec<ScmPullRequestSummary> {
    let Some(app) = crate::agent::permission_store::app_handle() else {
        return vec![];
    };
    let Ok(conn) = crate::db::get_global_db_connection(app) else {
        return vec![];
    };
    let Ok(mut stmt) = conn.prepare("SELECT repo_id, payload_json FROM scm_pr_cache") else {
        return vec![];
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return vec![];
    };
    let mut out = Vec::new();
    for row in rows.flatten() {
        if repo_ids.is_empty() || repo_ids.contains(&row.0) {
            if let Ok(pr) = serde_json::from_str::<ScmPullRequestSummary>(&row.1) {
                out.push(pr);
            }
        }
    }
    out
}

pub async fn sync_pull_requests_across_repos(
    repos: &[ScmRepository],
    state: &str,
) -> Vec<ScmPullRequestSummary> {
    let mut handles = Vec::new();
    for repo in repos {
        let Some(ctx) = remote_context_for_repo(repo) else {
            continue;
        };
        let Some(provider) = provider_impl(ctx.provider) else {
            continue;
        };
        let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
        // Only query providers with an active connection, or public GitHub repos gracefully
        if auth.token.is_none() && ctx.provider != ScmProviderKind::Github {
            continue;
        }
        let st = state.to_string();
        handles.push(tokio::spawn(async move {
            provider.list_prs(&ctx, &auth, &st).await
        }));
    }

    let mut all = Vec::new();
    for h in handles {
        if let Ok(Ok(prs)) = h.await {
            all.extend(prs);
        }
    }
    all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    cache_prs(&all);
    all
}

// ── GitHub Device Flow & Vanta Origin Login Flows ─────────────────────────────

struct PendingGitHubDevice {
    device_code: String,
    host: String,
    client_id: String,
}

lazy_static! {
    static ref GH_DEVICE_FLOWS: Mutex<HashMap<String, PendingGitHubDevice>> =
        Mutex::new(HashMap::new());
}

/// Start RFC 8628 GitHub Device Authorization Flow (OAuth) for desktop clients.
pub async fn start_github_device_oauth(
    host: Option<String>,
    client_id: String,
) -> Result<ScmOAuthDeviceStart, String> {
    let clean_host = host
        .map(|h| crate::scm::credentials::normalize_host(&h))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "github.com".to_string());
    let web_base = if clean_host == "github.com" {
        "https://github.com".to_string()
    } else {
        format!("https://{clean_host}")
    };
    let url = format!("{web_base}/login/device/code");
    let client = GitHubProvider::client()?;
    let resp = client
        .post(&url)
        .header("Accept", "application/json")
        .form(&[
            ("client_id", client_id.as_str()),
            ("scope", "repo read:org"),
        ])
        .send()
        .await
        .map_err(|e| format!("GitHub OAuth start failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub OAuth device error ({})", resp.status()));
    }
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;
    let device_code = body["device_code"]
        .as_str()
        .ok_or_else(|| "Missing device_code in response".to_string())?
        .to_string();
    let user_code = body["user_code"].as_str().unwrap_or("").to_string();
    let verification_url = body["verification_uri"]
        .as_str()
        .unwrap_or("https://github.com/login/device")
        .to_string();
    let interval_secs = body["interval"].as_u64().unwrap_or(5);
    let expires_in_secs = body["expires_in"].as_u64().unwrap_or(900);

    let flow_id = format!("ghdev-{}", uuid::Uuid::new_v4());
    GH_DEVICE_FLOWS.lock().insert(
        flow_id.clone(),
        PendingGitHubDevice {
            device_code,
            host: clean_host,
            client_id,
        },
    );

    Ok(ScmOAuthDeviceStart {
        flow_id,
        verification_url,
        user_code,
        interval_secs,
        expires_in_secs,
    })
}

pub async fn poll_github_device_oauth(
    flow_id: &str,
) -> Result<Option<ScmProviderConnection>, String> {
    let pending = {
        let map = GH_DEVICE_FLOWS.lock();
        map.get(flow_id)
            .map(|p| (p.device_code.clone(), p.host.clone(), p.client_id.clone()))
            .ok_or_else(|| "OAuth flow expired or unknown".to_string())?
    };

    let (device_code, host, client_id) = pending;
    let web_base = if host == "github.com" {
        "https://github.com".to_string()
    } else {
        format!("https://{host}")
    };
    let client = GitHubProvider::client()?;
    let resp = client
        .post(format!("{web_base}/login/oauth/access_token"))
        .header("Accept", "application/json")
        .form(&[
            ("client_id", client_id.as_str()),
            ("device_code", device_code.as_str()),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let body: Value = resp.json().await.map_err(|e| e.to_string())?;

    if let Some(err) = body["error"].as_str() {
        if err == "authorization_pending" || err == "slow_down" {
            return Ok(None);
        }
        GH_DEVICE_FLOWS.lock().remove(flow_id);
        return Err(format!("GitHub OAuth error: {err}"));
    }

    let access_token = body["access_token"]
        .as_str()
        .ok_or_else(|| "No access_token returned".to_string())?;
    let base_url = default_base_url(ScmProviderKind::Github, &host);
    let account = GitHubProvider.verify_token(&base_url, access_token).await?;
    let scopes: Vec<String> = body["scope"]
        .as_str()
        .unwrap_or("repo")
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let conn = save_connection(
        ScmProviderKind::Github,
        &format!("GitHub ({account})"),
        &host,
        Some(&base_url),
        ScmAuthKind::Oauth,
        Some(&account),
        Some(access_token),
        None,
        &scopes,
    )?;
    GH_DEVICE_FLOWS.lock().remove(flow_id);
    Ok(Some(conn))
}

/// Sign in to Vanta Origin with username/password to mint and store a scoped PAT
/// (the password itself is discarded immediately after exchange).
pub async fn login_origin_credentials(
    base_url: &str,
    login: &str,
    password: &str,
) -> Result<ScmProviderConnection, String> {
    let client = reqwest::Client::builder()
        .user_agent("HARU-SCM/1.0")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;

    let clean_base = base_url.trim().trim_end_matches('/');
    let login_resp = client
        .post(format!("{clean_base}/api/v1/auth/login"))
        .json(&json!({ "login": login.trim(), "password": password }))
        .send()
        .await
        .map_err(|e| format!("Origin login failed: {e}"))?;
    if !login_resp.status().is_success() {
        return Err(format!(
            "Origin login rejected ({}): {}",
            login_resp.status(),
            login_resp.text().await.unwrap_or_default()
        ));
    }

    let cookie_header: String = login_resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .collect::<Vec<_>>()
        .join("; ");

    let login_body: Value = login_resp.json().await.unwrap_or_else(|_| json!({}));
    if login_body.get("challenge_id").is_some() {
        return Err(
            "Origin requires multi-factor verification for password sign-in. Generate a Personal Access Token in Origin and connect using PAT auth."
                .to_string(),
        );
    }

    let mut token_req = client
        .post(format!("{clean_base}/api/v1/tokens"))
        .json(&json!({
            "name": "haru-desktop-scm",
            "scopes": ["repo:read", "repo:write", "account:read"]
        }));
    if !cookie_header.is_empty() {
        token_req = token_req.header(reqwest::header::COOKIE, &cookie_header);
    }
    let token_resp = token_req
        .send()
        .await
        .map_err(|e| format!("Failed to create Origin token: {e}"))?;
    if !token_resp.status().is_success() {
        return Err(format!(
            "Origin token creation failed ({}): {}",
            token_resp.status(),
            token_resp.text().await.unwrap_or_default()
        ));
    }
    let token_body: Value = token_resp.json().await.map_err(|e| e.to_string())?;
    let raw_token = token_body["token"]
        .as_str()
        .or_else(|| token_body["plaintext"].as_str())
        .ok_or_else(|| "Origin server did not return a plaintext token; please create a PAT in Origin web settings.".to_string())?;

    let host = crate::scm::credentials::normalize_host(clean_base);
    save_connection(
        ScmProviderKind::Origin,
        &format!("Origin ({login})"),
        &host,
        Some(clean_base),
        ScmAuthKind::Oauth,
        Some(login.trim()),
        Some(raw_token),
        None,
        &[
            "repo:read".into(),
            "repo:write".into(),
            "account:read".into(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scm::credentials::SecretValue;
    use crate::scm::types::{ScmAuthKind, ScmProviderConnection};
    use axum::extract::{Query, State};
    use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex as StdMutex};

    type Seen = Arc<StdMutex<Vec<String>>>;

    fn test_ctx(base_url: String) -> RepoRemoteContext {
        RepoRemoteContext {
            repo_id: "repo-1".to_string(),
            repo_name: "demo".to_string(),
            repo_path: "C:/demo".to_string(),
            provider: ScmProviderKind::Github,
            host: "github.com".to_string(),
            base_url,
            owner: "acme".to_string(),
            repo: "demo".to_string(),
            web_base_url: "https://github.com".to_string(),
        }
    }

    fn test_auth(token: &str) -> ResolvedProviderAuth {
        ResolvedProviderAuth {
            connection: Some(ScmProviderConnection {
                id: "conn-1".to_string(),
                provider: ScmProviderKind::Github,
                label: "GitHub".to_string(),
                host: "github.com".to_string(),
                base_url: "https://api.github.com".to_string(),
                auth_kind: ScmAuthKind::Pat,
                account: Some("me".to_string()),
                connected: true,
                token_preview: None,
                ssh_key_path: None,
                scopes: vec!["repo".to_string()],
                updated_at_ms: 0,
            }),
            token: Some(SecretValue::new(token.to_string())),
            ssh_key_path: None,
        }
    }

    async fn spawn_app(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        format!("http://{addr}")
    }

    fn authorization(headers: &HeaderMap) -> String {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    async fn mock_list_pulls(
        State(seen): State<Seen>,
        Query(query): Query<HashMap<String, String>>,
        headers: HeaderMap,
    ) -> Response {
        let page = query
            .get("page")
            .cloned()
            .unwrap_or_else(|| "1".to_string());
        seen.lock().unwrap().push(format!(
            "{}|state={}|per_page={}|page={page}",
            authorization(&headers),
            query.get("state").cloned().unwrap_or_default(),
            query.get("per_page").cloned().unwrap_or_default(),
        ));
        let host = headers
            .get("host")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("127.0.0.1");
        let items = if page == "1" {
            json!([
                {
                    "number": 1,
                    "title": "Merged one",
                    "state": "closed",
                    "merged_at": "2026-01-01T00:00:00Z",
                    "merged": true,
                    "user": {"login": "alice"},
                    "html_url": "https://github.com/acme/demo/pull/1",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-02T00:00:00Z"
                },
                {
                    "number": 2,
                    "title": "Closed unmerged",
                    "state": "closed",
                    "merged_at": null,
                    "user": {"login": "bob"},
                    "html_url": "https://github.com/acme/demo/pull/2",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-02T00:00:00Z"
                }
            ])
        } else {
            json!([
                {
                    "number": 3,
                    "title": "Merged two",
                    "state": "closed",
                    "merged": true,
                    "user": {"login": "carol"},
                    "html_url": "https://github.com/acme/demo/pull/3",
                    "created_at": "2026-01-01T00:00:00Z",
                    "updated_at": "2026-01-03T00:00:00Z"
                }
            ])
        };
        let mut response_headers = HeaderMap::new();
        if page == "1" {
            let next =
                format!("http://{host}/repos/acme/demo/pulls?state=closed&per_page=100&page=2");
            let link = format!("<{next}>; rel=\"next\", <{next}>; rel=\"last\"");
            response_headers.insert(
                axum::http::header::LINK,
                HeaderValue::from_str(&link).unwrap(),
            );
        }
        (response_headers, Json(items)).into_response()
    }

    async fn mock_detail_success(
        State(seen): State<Seen>,
        uri: Uri,
        headers: HeaderMap,
    ) -> Response {
        let auth = authorization(&headers);
        let path = uri.path().to_string();
        let query = uri.query().unwrap_or("").to_string();
        seen.lock().unwrap().push(format!("{auth}|{path}|{query}"));
        match path.as_str() {
            "/repos/acme/demo/pulls/7" => Json(json!({
                "number": 7,
                "title": "Open PR",
                "state": "open",
                "merged_at": null,
                "user": {"login": "alice"},
                "html_url": "https://github.com/acme/demo/pull/7",
                "head": {"sha": "abc1234", "ref": "feature"},
                "base": {"ref": "main"},
                "mergeable": true,
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z"
            }))
            .into_response(),
            "/repos/acme/demo/pulls/7/files" => {
                let mut response_headers = HeaderMap::new();
                let items = if query.contains("page=2") {
                    json!([{
                        "filename": "b.rs",
                        "status": "modified",
                        "additions": 2,
                        "deletions": 1,
                        "patch": "+b"
                    }])
                } else {
                    let host = headers
                        .get("host")
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or("127.0.0.1");
                    let next =
                        format!("http://{host}/repos/acme/demo/pulls/7/files?per_page=100&page=2");
                    response_headers.insert(
                        axum::http::header::LINK,
                        HeaderValue::from_str(&format!("<{next}>; rel=\"next\"")).unwrap(),
                    );
                    json!([{
                        "filename": "a.rs",
                        "status": "added",
                        "additions": 1,
                        "deletions": 0,
                        "patch": "+a"
                    }])
                };
                (response_headers, Json(items)).into_response()
            }
            "/repos/acme/demo/pulls/7/reviews" => Json(json!([{
                "id": 11,
                "state": "APPROVED",
                "user": {"login": "bob"},
                "body": "lgtm",
                "submitted_at": "2026-01-02T00:00:00Z",
                "commit_id": "abc1234"
            }]))
            .into_response(),
            "/repos/acme/demo/pulls/7/comments" => Json(json!([{
                "id": 21,
                "user": {"login": "bob"},
                "body": "nit",
                "path": "a.rs",
                "line": 3,
                "side": "RIGHT",
                "created_at": "2026-01-02T00:00:00Z"
            }]))
            .into_response(),
            "/repos/acme/demo/issues/7/comments" => Json(json!([{
                "id": 31,
                "user": {"login": "carol"},
                "body": "issue comment",
                "created_at": "2026-01-02T00:00:00Z"
            }]))
            .into_response(),
            "/repos/acme/demo/pulls/7/commits" => Json(json!([{
                "sha": "abc1234deadbeef",
                "commit": {
                    "message": "feat: thing\n\ndetails",
                    "author": {
                        "name": "Alice",
                        "email": "alice@example.com",
                        "date": "2026-01-02T00:00:00Z"
                    }
                }
            }]))
            .into_response(),
            "/repos/acme/demo/commits/abc1234/check-runs" => Json(json!({
                "total_count": 1,
                "check_runs": [{
                    "name": "ci",
                    "status": "completed",
                    "conclusion": "success",
                    "html_url": "https://github.com/acme/demo/runs/1"
                }]
            }))
            .into_response(),
            _ => (StatusCode::NOT_FOUND, Json(json!({"message": "not found"}))).into_response(),
        }
    }

    async fn mock_detail_failure(
        State(seen): State<Seen>,
        uri: Uri,
        headers: HeaderMap,
    ) -> Response {
        seen.lock()
            .unwrap()
            .push(format!("{}|{}", authorization(&headers), uri.path()));
        match uri.path() {
            "/repos/acme/demo/pulls/7" => Json(json!({
                "number": 7,
                "title": "PR",
                "state": "closed",
                "merged_at": "2026-01-01T00:00:00Z",
                "user": {"login": "alice"},
                "html_url": "https://github.com/acme/demo/pull/7",
                "head": {"sha": "abc1234"},
                "base": {"ref": "main"}
            }))
            .into_response(),
            "/repos/acme/demo/pulls/7/files" => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "message": "files backend exploded for ghp_testsecret123"
                })),
            )
                .into_response(),
            _ => Json(json!([])).into_response(),
        }
    }

    #[test]
    fn merged_state_is_consistent_across_fields() {
        let merged_by_flag = json!({
            "state": "closed",
            "merged": true,
            "merged_at": null
        });
        let merged_by_time = json!({
            "state": "closed",
            "merged_at": "2026-01-01T00:00:00Z"
        });
        let closed = json!({
            "state": "closed",
            "merged": false,
            "merged_at": null
        });
        let open = json!({"state": "open"});

        assert_eq!(github_pr_state(&merged_by_flag), "merged");
        assert_eq!(github_pr_state(&merged_by_time), "merged");
        assert_eq!(github_pr_state(&closed), "closed");
        assert_eq!(github_pr_state(&open), "open");

        assert_eq!(
            github_list_state_filter("merged"),
            ("closed".to_string(), true)
        );
        assert_eq!(
            github_list_state_filter("CLOSED"),
            ("closed".to_string(), false)
        );
        assert_eq!(github_list_state_filter("all"), ("all".to_string(), false));
        assert_eq!(
            github_list_state_filter("open"),
            ("open".to_string(), false)
        );
    }

    #[test]
    fn parses_next_link_and_rejects_unsafe_pagination_links() {
        let header = "<https://api.github.com/repositories/1/pulls?page=2>; rel=\"next\", <https://api.github.com/repositories/1/pulls?page=5>; rel=\"last\"";
        assert_eq!(
            parse_github_next_link(header).as_deref(),
            Some("https://api.github.com/repositories/1/pulls?page=2")
        );
        assert_eq!(
            parse_github_next_link("<https://api.github.com/x>; rel=\"prev\""),
            None
        );

        let base = "https://api.github.com";
        let current = "https://api.github.com/repos/a/b/pulls?per_page=100";
        assert_eq!(
            github_resolve_next_url(base, current, "/repos/a/b/pulls?page=2").unwrap(),
            "https://api.github.com/repos/a/b/pulls?page=2"
        );
        assert_eq!(
            github_resolve_next_url(base, current, "?page=2").unwrap(),
            "https://api.github.com/repos/a/b/pulls?page=2"
        );
        assert!(
            github_resolve_next_url(base, current, "https://evil.example/steal")
                .unwrap_err()
                .contains("cross-origin")
        );
        assert!(
            github_resolve_next_url(base, current, "https://user:pass@api.github.com/x")
                .unwrap_err()
                .contains("credentials")
        );
    }

    #[test]
    fn api_errors_are_actionable_and_redact_tokens() {
        let body = r#"{"message":"Validation Failed for ghp_secret123","errors":[{"field":"head","code":"invalid"}]}"#;
        let error = github_api_error(
            "GitHub PR files request failed",
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            body,
            Some("ghp_secret123"),
        );
        assert!(error.contains("GitHub PR files request failed"));
        assert!(error.contains("422"));
        assert!(error.contains("Validation Failed"));
        assert!(error.contains("head: invalid"));
        assert!(error.contains("[REDACTED]"));
        assert!(!error.contains("ghp_secret123"));
    }

    #[tokio::test]
    async fn list_prs_paginates_and_filters_merged_state() {
        let seen: Seen = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .route("/repos/acme/demo/pulls", get(mock_list_pulls))
            .with_state(seen.clone());
        let base = spawn_app(app).await;
        let ctx = test_ctx(base);
        let auth = test_auth("ghp_testsecret123");

        let prs = GitHubProvider
            .list_prs(&ctx, &auth, "merged")
            .await
            .unwrap();

        assert_eq!(prs.len(), 2);
        assert_eq!(prs[0].number, 1);
        assert_eq!(prs[0].state, "merged");
        assert_eq!(prs[1].number, 3);
        assert_eq!(prs[1].state, "merged");

        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| request
            .starts_with("Bearer ghp_testsecret123|state=closed|per_page=100|page=")));
    }

    #[tokio::test]
    async fn get_pr_detail_paginates_subrequests_and_reports_merged_state() {
        let seen: Seen = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .fallback(mock_detail_success)
            .with_state(seen.clone());
        let base = spawn_app(app).await;
        let ctx = test_ctx(base);
        let auth = test_auth("ghp_testsecret123");

        let detail = GitHubProvider.get_pr_detail(&ctx, &auth, 7).await.unwrap();

        assert_eq!(detail.summary.state, "open");
        assert_eq!(detail.files.len(), 2);
        assert_eq!(detail.files[0].path, "a.rs");
        assert_eq!(detail.files[1].path, "b.rs");
        assert_eq!(detail.reviews.len(), 1);
        assert_eq!(detail.reviews[0].state, "approved");
        assert_eq!(detail.comments.len(), 2);
        assert_eq!(detail.commits.len(), 1);
        assert_eq!(detail.commits[0].short_sha, "abc1234");
        assert_eq!(detail.checks.len(), 1);
        assert_eq!(detail.summary.ci_status, "success");

        let requests = seen.lock().unwrap().clone();
        assert!(requests.iter().any(|request| request
            .starts_with("Bearer ghp_testsecret123|/repos/acme/demo/pulls/7/files|")
            && request.contains("page=2")));
    }

    async fn mock_detail_bots(uri: Uri) -> Response {
        match uri.path() {
            "/repos/acme/demo/pulls/9" => Json(json!({
                "number": 9,
                "title": "Bot PR",
                "state": "open",
                "merged_at": null,
                "user": {
                    "login": "Dependabot[bot]",
                    "avatar_url": "https://avatars.example/dependabot"
                },
                "html_url": "https://github.com/acme/demo/pull/9",
                "base": {"ref": "main"},
                "requested_reviewers": [
                    {
                        "login": "github-actions[bot]",
                        "avatar_url": "https://avatars.example/gha"
                    },
                    {
                        "login": "acme/team",
                        "slug": "team",
                        "avatar_url": "https://avatars.example/team"
                    }
                ],
                "assignees": [{
                    "login": "Alice",
                    "avatar_url": "https://avatars.example/alice"
                }],
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z"
            }))
            .into_response(),
            "/repos/acme/demo/pulls/9/files" => Json(json!([])).into_response(),
            "/repos/acme/demo/pulls/9/reviews" => Json(json!([{
                "id": 1,
                "state": "COMMENTED",
                "user": {
                    "login": "Copilot[bot]",
                    "avatar_url": "https://avatars.example/copilot"
                },
                "body": "review"
            }]))
            .into_response(),
            "/repos/acme/demo/pulls/9/comments" => Json(json!([{
                "id": 2,
                "user": {
                    "login": "codecov[bot]",
                    "avatar_url": "https://avatars.example/codecov"
                },
                "body": "inline"
            }]))
            .into_response(),
            "/repos/acme/demo/issues/9/comments" => Json(json!([{
                "id": 3,
                "user": {
                    "login": "dependabot[bot]",
                    "avatar_url": "https://avatars.example/dependabot"
                },
                "body": "issue"
            }]))
            .into_response(),
            "/repos/acme/demo/pulls/9/commits" => Json(json!([])).into_response(),
            _ => Json(json!([])).into_response(),
        }
    }

    #[tokio::test]
    async fn get_pr_detail_maps_avatar_urls_including_github_app_bots() {
        let app = Router::new().fallback(mock_detail_bots);
        let base = spawn_app(app).await;
        let ctx = test_ctx(base);
        let auth = test_auth("ghp_testsecret123");

        let detail = GitHubProvider.get_pr_detail(&ctx, &auth, 9).await.unwrap();

        let expected: BTreeMap<String, String> = [
            (
                "dependabot[bot]".to_string(),
                "https://avatars.example/dependabot".to_string(),
            ),
            (
                "github-actions[bot]".to_string(),
                "https://avatars.example/gha".to_string(),
            ),
            (
                "copilot[bot]".to_string(),
                "https://avatars.example/copilot".to_string(),
            ),
            (
                "codecov[bot]".to_string(),
                "https://avatars.example/codecov".to_string(),
            ),
            (
                "alice".to_string(),
                "https://avatars.example/alice".to_string(),
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(detail.avatar_urls, expected);
        assert!(!detail.avatar_urls.contains_key("team"));
        assert!(!detail.avatar_urls.contains_key("acme/team"));

        let serialized = serde_json::to_value(&detail).unwrap();
        assert_eq!(
            serialized["avatarUrls"]["dependabot[bot]"],
            "https://avatars.example/dependabot"
        );
    }

    #[tokio::test]
    async fn get_pr_detail_surfaces_subrequest_failure_without_leaking_token() {
        let seen: Seen = Arc::new(StdMutex::new(Vec::new()));
        let app = Router::new()
            .fallback(mock_detail_failure)
            .with_state(seen.clone());
        let base = spawn_app(app).await;
        let ctx = test_ctx(base);
        let auth = test_auth("ghp_testsecret123");

        let error = GitHubProvider
            .get_pr_detail(&ctx, &auth, 7)
            .await
            .unwrap_err();

        assert!(error.contains("GitHub PR files request failed"));
        assert!(error.contains("500"));
        assert!(error.contains("files backend exploded"));
        assert!(error.contains("[REDACTED]"));
        assert!(!error.contains("ghp_testsecret123"));
    }
}
