use super::common::*;
use super::{RequestSpec, SecretMap};
use crate::connectors::net::validate_url;
use serde_json::{json, Map, Value};

const DEFAULT_BASE_URL: &str = "https://backend.composio.dev/api/v3";
const DEFAULT_EXECUTE_PATH: &str = "/tools/execute/{action_slug}";

fn allow_private(config: &Value) -> bool {
    config_bool(config, "allow_private").unwrap_or(false)
}

fn base_url(config: &Value) -> Result<String, String> {
    let raw = config_str(config, "base_url").unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let parsed = validate_url(&raw, allow_private(config))?;
    Ok(parsed.to_string().trim_end_matches('/').to_string())
}

fn validate_slug(slug: &str) -> Result<(), String> {
    if slug.is_empty() {
        return Err("Composio action_slug is required.".to_string());
    }
    if slug.len() > 200
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(
            "Composio action_slug must contain only letters, digits, '_', '-' or '.'.".to_string(),
        );
    }
    Ok(())
}

fn execute_url(config: &Value, slug: &str) -> Result<String, String> {
    let base = base_url(config)?;
    let template =
        config_str(config, "execute_path").unwrap_or_else(|| DEFAULT_EXECUTE_PATH.to_string());
    if template
        .chars()
        .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(
            "Composio execute_path contains invalid whitespace/control characters.".to_string(),
        );
    }
    let encoded = encode_segment(slug);
    let path = if template.contains("{action_slug}") {
        template.replace("{action_slug}", &encoded)
    } else {
        format!("{}/{}", template.trim_end_matches('/'), encoded)
    };
    let path = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let url = join_url(&base, &path);
    validate_url(&url, allow_private(config))?;
    Ok(url)
}

fn headers(api_key: &str) -> Vec<(String, String)> {
    vec![
        ("x-api-key".to_string(), api_key.to_string()),
        ("Accept".to_string(), "application/json".to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
        ("User-Agent".to_string(), "Haru-Connectors".to_string()),
    ]
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let api_key = require_secret(secrets, "api_key", "composio")?;
    let auth = headers(api_key);
    match action {
        "test" => {
            let base = base_url(config)?;
            let url = append_query_pairs(&join_url(&base, "/toolkits"), &[("limit".to_string(), "1".to_string())])?;
            validate_url(&url, allow_private(config))?;
            Ok(empty_request("GET", url, auth))
        }
        "execute" => {
            let slug = require_param(
                params,
                &["action_slug", "actionSlug", "action", "tool_slug", "slug"],
                "action_slug",
            )?;
            validate_slug(&slug)?;
            let url = execute_url(config, &slug)?;
            let mut body = Map::new();
            if let Some(Value::Object(extra)) = params.get("body") {
                for (key, value) in extra {
                    body.insert(key.clone(), value.clone());
                }
            }
            if let Some(user_id) = param_str(params, &["user_id", "userId"]) {
                body.insert("user_id".to_string(), Value::String(user_id));
            } else if let Some(user_id) = config_str(config, "user_id") {
                body.entry("user_id".to_string())
                    .or_insert(Value::String(user_id));
            }
            if let Some(account_id) =
                param_str(params, &["connected_account_id", "connectedAccountId"])
            {
                body.insert(
                    "connected_account_id".to_string(),
                    Value::String(account_id),
                );
            }
            let explicit_arguments = params
                .get("arguments")
                .or_else(|| params.get("params"))
                .or_else(|| params.get("input"))
                .filter(|value| !value.is_null())
                .cloned();
            let arguments = if let Some(arguments) = explicit_arguments {
                if !arguments.is_object() {
                    return Err("Composio 'arguments' must be a JSON object.".to_string());
                }
                Some(arguments)
            } else if body.contains_key("arguments") {
                None
            } else {
                let mut rest = Map::new();
                if let Some(map) = params.as_object() {
                    for (key, value) in map {
                        if matches!(
                            key.as_str(),
                            "action_slug"
                                | "actionSlug"
                                | "action"
                                | "tool_slug"
                                | "slug"
                                | "user_id"
                                | "userId"
                                | "connected_account_id"
                                | "connectedAccountId"
                                | "body"
                        ) {
                            continue;
                        }
                        rest.insert(key.clone(), value.clone());
                    }
                }
                Some(Value::Object(rest))
            };
            if let Some(arguments) = arguments {
                body.insert("arguments".to_string(), arguments);
            } else if !body.contains_key("arguments") {
                body.insert("arguments".to_string(), json!({}));
            }
            Ok(json_body_request("POST", url, auth, Value::Object(body)))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'composio'. Available actions: test, execute."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::adapters::RequestBody;
    use std::collections::BTreeMap;

    fn secret_map() -> SecretMap {
        let mut map = BTreeMap::new();
        map.insert("api_key".to_string(), "comp_test_key".to_string());
        map
    }

    fn body_of(spec: &RequestSpec) -> &Value {
        match &spec.body {
            RequestBody::Json(body) => body,
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn composio_execute_uses_default_base_and_x_api_key() {
        let config = json!({ "user_id": "user-1" });
        let spec = build(
            &config,
            &secret_map(),
            "execute",
            &json!({
                "action_slug": "GITHUB_CREATE_AN_ISSUE",
                "arguments": { "owner": "acme", "repo": "app", "title": "Hi" }
            }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(
            spec.url,
            "https://backend.composio.dev/api/v3/tools/execute/GITHUB_CREATE_AN_ISSUE"
        );
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "x-api-key" && v == "comp_test_key"));
        let body = body_of(&spec);
        assert_eq!(body["user_id"], "user-1");
        assert_eq!(body["arguments"]["owner"], "acme");
    }

    #[test]
    fn composio_custom_base_and_execute_path() {
        let config = json!({
            "base_url": "https://composio.example.com/v3/",
            "execute_path": "/actions/run",
            "user_id": "u"
        });
        let spec = build(
            &config,
            &secret_map(),
            "execute",
            &json!({ "action_slug": "SLACK_SEND", "connected_account_id": "ca_1", "channel": "C1" }),
        )
        .unwrap();
        assert_eq!(
            spec.url,
            "https://composio.example.com/v3/actions/run/SLACK_SEND"
        );
        let body = body_of(&spec);
        assert_eq!(body["connected_account_id"], "ca_1");
        assert_eq!(body["arguments"]["channel"], "C1");
        assert!(build(
            &json!({ "base_url": "http://169.254.169.254/latest", "allow_private": true }),
            &secret_map(),
            "execute",
            &json!({ "action_slug": "X" })
        )
        .is_err());
        assert!(build(
            &config,
            &secret_map(),
            "execute",
            &json!({ "action_slug": "bad/slug" })
        )
        .is_err());
    }
}
