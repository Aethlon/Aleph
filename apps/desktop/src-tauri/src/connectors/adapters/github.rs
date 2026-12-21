use super::common::*;
use super::{RequestSpec, SecretMap};
use serde_json::{json, Map, Value};

const BASE: &str = "https://api.github.com";

fn headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), format!("Bearer {token}")),
        (
            "Accept".to_string(),
            "application/vnd.github+json".to_string(),
        ),
        ("X-GitHub-Api-Version".to_string(), "2022-11-28".to_string()),
        ("User-Agent".to_string(), "Haru-Connectors".to_string()),
    ]
}

fn repo_parts(config: &Value, params: &Value) -> Result<(String, String), String> {
    let owner = param_str(params, &["owner", "org", "owner_login"])
        .or_else(|| config_str(config, "owner"))
        .ok_or_else(|| {
            "GitHub connector needs 'owner' (set it in config or pass owner in params).".to_string()
        })?;
    let repo = param_str(params, &["repo", "repository"])
        .or_else(|| config_str(config, "repo"))
        .ok_or_else(|| {
            "GitHub connector needs 'repo' (set it in config or pass repo in params).".to_string()
        })?;
    if owner.contains('/') || repo.contains('/') {
        return Err("GitHub 'owner' and 'repo' must be single path segments.".to_string());
    }
    Ok((owner, repo))
}

fn repo_path(config: &Value, params: &Value) -> Result<String, String> {
    let (owner, repo) = repo_parts(config, params)?;
    Ok(format!(
        "/repos/{}/{}",
        encode_segment(&owner),
        encode_segment(&repo)
    ))
}

fn per_page(params: &Value) -> Option<u64> {
    param_u64(params, &["per_page", "perPage"]).map(|n| n.clamp(1, 100))
}

fn page(params: &Value) -> Option<u64> {
    param_u64(params, &["page"]).map(|n| n.max(1))
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let token = require_secret(secrets, "token", "github")?;
    let auth = headers(token);
    match action {
        "test" => Ok(empty_request("GET", format!("{BASE}/user"), auth)),
        "get_repo" => {
            let path = repo_path(config, params)?;
            Ok(empty_request("GET", join_url(BASE, &path), auth))
        }
        "list_issues" => {
            let path = format!("{}/issues", repo_path(config, params)?);
            let mut pairs = Vec::new();
            push_opt_str(&mut pairs, "state", param_str(params, &["state"]));
            push_opt_str(&mut pairs, "labels", param_str(params, &["labels"]));
            push_opt_u64(&mut pairs, "per_page", per_page(params));
            push_opt_u64(&mut pairs, "page", page(params));
            let url = append_query_pairs(&join_url(BASE, &path), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        "create_issue" => {
            let path = format!("{}/issues", repo_path(config, params)?);
            let title = require_param(params, &["title"], "title")?;
            let mut body = Map::new();
            body.insert("title".to_string(), Value::String(title));
            insert_str(
                &mut body,
                "body",
                param_str(params, &["body", "description"]),
            );
            if let Some(labels) = params.get("labels") {
                if !labels.is_null() {
                    let list = string_array_value(labels, "labels")?;
                    body.insert(
                        "labels".to_string(),
                        Value::Array(list.into_iter().map(Value::String).collect()),
                    );
                }
            }
            Ok(json_body_request(
                "POST",
                join_url(BASE, &path),
                auth,
                Value::Object(body),
            ))
        }
        "list_pull_requests" => {
            let path = format!("{}/pulls", repo_path(config, params)?);
            let mut pairs = Vec::new();
            push_opt_str(&mut pairs, "state", param_str(params, &["state"]));
            push_opt_u64(&mut pairs, "per_page", per_page(params));
            push_opt_u64(&mut pairs, "page", page(params));
            let url = append_query_pairs(&join_url(BASE, &path), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        "get_pull_request" => {
            let number = require_u64(params, &["number", "pull_number"], "number")?;
            let path = format!("{}/pulls/{number}", repo_path(config, params)?);
            Ok(empty_request("GET", join_url(BASE, &path), auth))
        }
        "comment_issue" => {
            let number = require_u64(
                params,
                &["number", "issue_number", "pull_number"],
                "number",
            )?;
            let body_text = require_param(params, &["body", "comment", "text"], "body")?;
            let path = format!("{}/issues/{number}/comments", repo_path(config, params)?);
            Ok(json_body_request(
                "POST",
                join_url(BASE, &path),
                auth,
                json!({ "body": body_text }),
            ))
        }
        "list_checks" => {
            let git_ref = require_param(params, &["ref", "sha"], "ref")?;
            let path = format!(
                "{}/commits/{}/check-runs",
                repo_path(config, params)?,
                encode_segment(&git_ref)
            );
            Ok(empty_request("GET", join_url(BASE, &path), auth))
        }
        "search_code" => {
            let q = require_param(params, &["q", "query"], "q")?;
            let mut pairs = vec![("q".to_string(), q)];
            push_opt_u64(&mut pairs, "per_page", per_page(params));
            let url = append_query_pairs(&format!("{BASE}/search/code"), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        "search_issues" => {
            let q = require_param(params, &["q", "query"], "q")?;
            let mut pairs = vec![("q".to_string(), q)];
            push_opt_u64(&mut pairs, "per_page", per_page(params));
            let url = append_query_pairs(&format!("{BASE}/search/issues"), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'github'. Available actions: test, get_repo, list_issues, create_issue, list_pull_requests, get_pull_request, comment_issue, list_checks, search_code, search_issues."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::adapters::RequestBody;
    use std::collections::BTreeMap;

    fn secret_map(token: &str) -> SecretMap {
        let mut map = BTreeMap::new();
        map.insert("token".to_string(), token.to_string());
        map
    }

    #[test]
    fn github_create_issue_builds_post_with_auth_header_and_body() {
        let config = json!({ "owner": "acme", "repo": "app" });
        let secrets = secret_map("ghp_secret_token");
        let params = json!({ "title": "Bug report", "body": "Details", "labels": ["bug", "p1"] });
        let spec = build(&config, &secrets, "create_issue", &params).unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://api.github.com/repos/acme/app/issues");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer ghp_secret_token"));
        match spec.body {
            RequestBody::Json(body) => {
                assert_eq!(body["title"], "Bug report");
                assert_eq!(body["body"], "Details");
                assert_eq!(body["labels"], json!(["bug", "p1"]));
            }
            other => panic!("unexpected body: {other:?}"),
        }
    }

    #[test]
    fn github_list_issues_uses_param_override_and_query() {
        let config = json!({ "owner": "acme", "repo": "app" });
        let secrets = secret_map("token");
        let spec = build(
            &config,
            &secrets,
            "list_issues",
            &json!({ "owner": "other", "repo": "repo", "state": "open", "per_page": 500 }),
        )
        .unwrap();
        assert_eq!(spec.method, "GET");
        assert!(spec
            .url
            .starts_with("https://api.github.com/repos/other/repo/issues?"));
        assert!(spec.url.contains("state=open"));
        assert!(spec.url.contains("per_page=100"));
    }

    #[test]
    fn github_test_search_and_missing_inputs() {
        let config = json!({});
        let secrets = secret_map("token");
        let test = build(&config, &secrets, "test", &json!({})).unwrap();
        assert_eq!(test.url, "https://api.github.com/user");
        let search = build(
            &config,
            &secrets,
            "search_code",
            &json!({ "q": "fn main repo:x" }),
        )
        .unwrap();
        assert!(search
            .url
            .starts_with("https://api.github.com/search/code?q="));
        assert!(search.url.contains("fn+main+repo%3Ax"));

        assert!(build(&config, &secrets, "get_repo", &json!({})).is_err());
        assert!(build(&config, &SecretMap::new(), "test", &json!({})).is_err());
        assert!(build(&config, &secrets, "nope", &json!({})).is_err());
        let checks = build(
            &json!({ "owner": "a", "repo": "b" }),
            &secrets,
            "list_checks",
            &json!({ "ref": "feature/x" }),
        )
        .unwrap();
        assert!(checks.url.contains("/commits/feature%2Fx/check-runs"));
    }
}
