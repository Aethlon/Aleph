use super::common::*;
use super::{RequestBody, RequestSpec, SecretMap};
use base64::Engine as _;
use serde_json::Value;

const BASE: &str = "https://api.twilio.com/2010-04-01";

fn basic_auth(account_sid: &str, auth_token: &str) -> String {
    let raw = format!("{account_sid}:{auth_token}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
    )
}

fn headers(account_sid: &str, auth_token: &str) -> Vec<(String, String)> {
    vec![
        (
            "Authorization".to_string(),
            basic_auth(account_sid, auth_token),
        ),
        ("Accept".to_string(), "application/json".to_string()),
    ]
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let account_sid = require_secret(secrets, "account_sid", "sms")?;
    let auth_token = require_secret(secrets, "auth_token", "sms")?;
    if account_sid.contains('/') || account_sid.contains(' ') {
        return Err("Twilio account_sid is not a valid account identifier.".to_string());
    }
    let auth = headers(account_sid, auth_token);
    let account_base = format!("{BASE}/Accounts/{}", encode_segment(account_sid));
    match action {
        "test" => Ok(empty_request("GET", format!("{account_base}.json"), auth)),
        "send_sms" => {
            let to = require_param(params, &["to", "to_number", "toNumber"], "to")?;
            let from = param_str(params, &["from", "from_number", "fromNumber"])
                .or_else(|| config_str(config, "from_number"))
                .ok_or_else(|| {
                    "SMS connector needs a 'from' number (set config from_number or pass from in params)."
                        .to_string()
                })?;
            let body_text = require_param(params, &["body", "message", "text"], "body")?;
            let mut form_headers = auth;
            form_headers.push((
                "Content-Type".to_string(),
                "application/x-www-form-urlencoded".to_string(),
            ));
            Ok(RequestSpec {
                method: "POST".to_string(),
                url: format!("{account_base}/Messages.json"),
                headers: form_headers,
                body: RequestBody::Form(vec![
                    ("To".to_string(), to),
                    ("From".to_string(), from),
                    ("Body".to_string(), body_text),
                ]),
            })
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'sms'. Available actions: test, send_sms."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn secret_map() -> SecretMap {
        let mut map = BTreeMap::new();
        map.insert("account_sid".to_string(), "AC123".to_string());
        map.insert("auth_token".to_string(), "twilio-token".to_string());
        map
    }

    #[test]
    fn sms_send_builds_form_body_and_basic_auth() {
        let config = json!({ "from_number": "+15550001111" });
        let spec = build(
            &config,
            &secret_map(),
            "send_sms",
            &json!({ "to": "+15552223333", "body": "Deploy done" }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(
            spec.url,
            "https://api.twilio.com/2010-04-01/Accounts/AC123/Messages.json"
        );
        let auth = spec
            .headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.as_str())
            .unwrap();
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("AC123:twilio-token")
        );
        assert_eq!(auth, expected);
        match &spec.body {
            RequestBody::Form(pairs) => {
                assert!(pairs.contains(&("To".to_string(), "+15552223333".to_string())));
                assert!(pairs.contains(&("From".to_string(), "+15550001111".to_string())));
                assert!(pairs.contains(&("Body".to_string(), "Deploy done".to_string())));
            }
            other => panic!("expected form body, got {other:?}"),
        }
    }

    #[test]
    fn sms_test_and_missing_secret_validation() {
        let spec = build(&json!({}), &secret_map(), "test", &json!({})).unwrap();
        assert_eq!(spec.method, "GET");
        assert_eq!(
            spec.url,
            "https://api.twilio.com/2010-04-01/Accounts/AC123.json"
        );

        let mut missing = SecretMap::new();
        missing.insert("account_sid".to_string(), "AC123".to_string());
        assert!(build(&json!({}), &missing, "test", &json!({})).is_err());
        assert!(build(
            &json!({}),
            &secret_map(),
            "send_sms",
            &json!({ "to": "+1", "body": "hi" })
        )
        .is_err());
    }
}
