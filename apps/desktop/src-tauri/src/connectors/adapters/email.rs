use super::common::*;
use super::{RequestSpec, SecretMap};
use serde_json::{Map, Value};

const BASE: &str = "https://api.resend.com";

fn headers(api_key: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), format!("Bearer {api_key}")),
        ("Accept".to_string(), "application/json".to_string()),
    ]
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let api_key = require_secret(secrets, "api_key", "email")?;
    let auth = headers(api_key);
    match action {
        "test" => Ok(empty_request("GET", format!("{BASE}/domains"), auth)),
        "send_email" => {
            let from = param_str(params, &["from"])
                .or_else(|| config_str(config, "from"))
                .ok_or_else(|| {
                    "Email connector needs a 'from' address (set it in config or pass from in params)."
                        .to_string()
                })?;
            let to_value = params
                .get("to")
                .filter(|value| !value.is_null())
                .or_else(|| config.get("default_to").filter(|value| !value.is_null()))
                .cloned()
                .ok_or_else(|| {
                    "Email send_email needs 'to' (pass it in params or set config default_to)."
                        .to_string()
                })?;
            let to = string_or_array_value(&to_value, "to")?;
            let subject = require_param(params, &["subject"], "subject")?;
            let html = param_str(params, &["html"]);
            let text = param_str(params, &["text"]);
            if html.is_none() && text.is_none() {
                return Err("Email send_email needs 'html' or 'text'.".to_string());
            }
            let mut body = Map::new();
            body.insert("from".to_string(), Value::String(from));
            body.insert("to".to_string(), to);
            body.insert("subject".to_string(), Value::String(subject));
            insert_str(&mut body, "html", html);
            insert_str(&mut body, "text", text);
            for key in ["cc", "bcc"] {
                if let Some(value) = params.get(key).filter(|value| !value.is_null()) {
                    body.insert(key.to_string(), string_or_array_value(value, key)?);
                }
            }
            insert_str(
                &mut body,
                "reply_to",
                param_str(params, &["reply_to", "replyTo"]),
            );
            Ok(json_body_request(
                "POST",
                format!("{BASE}/emails"),
                auth,
                Value::Object(body),
            ))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'email'. Available actions: test, send_email."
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
        map.insert("api_key".to_string(), "re_test_key".to_string());
        map
    }

    fn body_of(spec: &RequestSpec) -> &Value {
        match &spec.body {
            RequestBody::Json(body) => body,
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn email_send_uses_config_from_and_default_to() {
        let config = json!({ "from": "Haru <haru@example.com>", "default_to": "ops@example.com" });
        let spec = build(
            &config,
            &secret_map(),
            "send_email",
            &json!({ "subject": "Hello", "text": "Body text" }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://api.resend.com/emails");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer re_test_key"));
        let body = body_of(&spec);
        assert_eq!(body["from"], "Haru <haru@example.com>");
        assert_eq!(body["to"], "ops@example.com");
        assert_eq!(body["subject"], "Hello");
        assert_eq!(body["text"], "Body text");
    }

    #[test]
    fn email_send_requires_body_content_and_accepts_recipient_array() {
        let config = json!({ "from": "haru@example.com" });
        let err = build(
            &config,
            &secret_map(),
            "send_email",
            &json!({ "to": "a@example.com", "subject": "No body" }),
        )
        .unwrap_err();
        assert!(err.contains("html") || err.contains("text"));

        let spec = build(
            &config,
            &secret_map(),
            "send_email",
            &json!({
                "to": ["a@example.com", "b@example.com"],
                "subject": "Hi",
                "html": "<p>Hi</p>",
                "cc": "c@example.com"
            }),
        )
        .unwrap();
        assert_eq!(
            body_of(&spec)["to"],
            json!(["a@example.com", "b@example.com"])
        );
        assert_eq!(body_of(&spec)["cc"], "c@example.com");
    }

    #[test]
    fn email_test_uses_domains_endpoint() {
        let spec = build(&json!({}), &secret_map(), "test", &json!({})).unwrap();
        assert_eq!(spec.method, "GET");
        assert_eq!(spec.url, "https://api.resend.com/domains");
    }
}
