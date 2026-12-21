use super::common::*;
use super::{RequestSpec, SecretMap};
use serde_json::{Map, Value};

const BASE: &str = "https://slack.com/api";

fn headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), format!("Bearer {token}")),
        ("Accept".to_string(), "application/json".to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
    ]
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let token = require_secret(secrets, "token", "slack")?;
    let auth = headers(token);
    match action {
        "test" => Ok(json_body_request(
            "POST",
            format!("{BASE}/auth.test"),
            auth,
            serde_json::json!({}),
        )),
        "post_message" => {
            let channel = param_str(params, &["channel", "channel_id"])
                .or_else(|| config_str(config, "channel"))
                .ok_or_else(|| {
                    "Slack post_message needs 'channel' (set it in config or pass channel in params)."
                        .to_string()
                })?;
            let text = require_param(params, &["text", "message"], "text")?;
            let mut body = Map::new();
            body.insert("channel".to_string(), Value::String(channel));
            body.insert("text".to_string(), Value::String(text));
            if let Some(blocks) = params.get("blocks") {
                if !blocks.is_null() {
                    if !blocks.is_array() {
                        return Err("Slack 'blocks' must be an array of Block Kit objects.".to_string());
                    }
                    body.insert("blocks".to_string(), blocks.clone());
                }
            }
            insert_str(&mut body, "thread_ts", param_str(params, &["thread_ts", "threadTs"]));
            Ok(json_body_request(
                "POST",
                format!("{BASE}/chat.postMessage"),
                auth,
                Value::Object(body),
            ))
        }
        "list_channels" => {
            let mut pairs = Vec::new();
            push_opt_u64(
                &mut pairs,
                "limit",
                param_u64(params, &["limit"]).map(|n| n.clamp(1, 1000)),
            );
            push_opt_str(&mut pairs, "cursor", param_str(params, &["cursor"]));
            push_opt_str(
                &mut pairs,
                "types",
                param_str(params, &["types"]).or_else(|| Some("public_channel,private_channel".to_string())),
            );
            let url = append_query_pairs(&format!("{BASE}/conversations.list"), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        "list_messages" => {
            let channel = param_str(params, &["channel", "channel_id"])
                .or_else(|| config_str(config, "channel"))
                .ok_or_else(|| {
                    "Slack list_messages needs 'channel' (set it in config or pass channel in params)."
                        .to_string()
                })?;
            let mut pairs = vec![("channel".to_string(), channel)];
            push_opt_u64(
                &mut pairs,
                "limit",
                param_u64(params, &["limit"]).map(|n| n.clamp(1, 1000)),
            );
            push_opt_str(&mut pairs, "oldest", param_str(params, &["oldest"]));
            push_opt_str(&mut pairs, "latest", param_str(params, &["latest"]));
            push_opt_str(&mut pairs, "cursor", param_str(params, &["cursor"]));
            let url = append_query_pairs(&format!("{BASE}/conversations.history"), &pairs)?;
            Ok(empty_request("GET", url, auth))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'slack'. Available actions: test, post_message, list_channels, list_messages."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::adapters::RequestBody;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn secret_map() -> SecretMap {
        let mut map = BTreeMap::new();
        map.insert("token".to_string(), "xoxb-test-token".to_string());
        map
    }

    fn body_of(spec: &RequestSpec) -> &Value {
        match &spec.body {
            RequestBody::Json(body) => body,
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn slack_post_message_uses_config_channel_and_bearer_token() {
        let config = json!({ "channel": "#general" });
        let spec = build(
            &config,
            &secret_map(),
            "post_message",
            &json!({ "text": "Deploy finished" }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://slack.com/api/chat.postMessage");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer xoxb-test-token"));
        let body = body_of(&spec);
        assert_eq!(body["channel"], "#general");
        assert_eq!(body["text"], "Deploy finished");
    }

    #[test]
    fn slack_history_builds_query_and_requires_channel() {
        let config = json!({ "channel": "C123" });
        let spec = build(
            &config,
            &secret_map(),
            "list_messages",
            &json!({ "limit": 5000, "oldest": "1700000000.000000" }),
        )
        .unwrap();
        assert_eq!(spec.method, "GET");
        assert!(spec
            .url
            .starts_with("https://slack.com/api/conversations.history?"));
        assert!(spec.url.contains("channel=C123"));
        assert!(spec.url.contains("limit=1000"));
        assert!(spec.url.contains("oldest=1700000000.000000"));
        assert!(build(&json!({}), &secret_map(), "list_messages", &json!({})).is_err());
    }

    #[test]
    fn slack_list_channels_and_test() {
        let spec = build(&json!({}), &secret_map(), "list_channels", &json!({})).unwrap();
        assert!(spec.url.contains("types=public_channel%2Cprivate_channel"));
        let test = build(&json!({}), &secret_map(), "test", &json!({})).unwrap();
        assert_eq!(test.url, "https://slack.com/api/auth.test");
        assert_eq!(test.method, "POST");
    }
}
