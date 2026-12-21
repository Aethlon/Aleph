use super::common::*;
use super::{RequestBody, RequestSpec, SecretMap};
use crate::connectors::net::validate_url;
use serde_json::{Map, Value};

fn allow_private(config: &Value) -> bool {
    config_bool(config, "allow_private").unwrap_or(false)
}

fn resolve_url(config: &Value, params: &Value) -> Result<String, String> {
    let raw = param_str(params, &["url"])
        .or_else(|| config_str(config, "url"))
        .ok_or_else(|| "Webhook connector needs a 'url' in config.".to_string())?;
    let parsed = validate_url(&raw, allow_private(config))?;
    Ok(parsed.to_string())
}

fn normalize_template(value: &Value) -> Value {
    match value {
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Value::Null;
            }
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    return parsed;
                }
            }
            value.clone()
        }
        other => other.clone(),
    }
}

fn lookup_param<'a>(params: &'a Value, key: &str) -> Option<&'a Value> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let mut current = params;
    for part in key.split('.') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        current = match current {
            Value::Object(map) => map.get(part)?,
            Value::Array(items) => part.parse::<usize>().ok().and_then(|i| items.get(i))?,
            _ => return None,
        };
    }
    Some(current)
}

fn render_string(template: &str, params: &Value) -> Value {
    // An exact "{{path}}" placeholder preserves the JSON type of the value.
    if let Some(inner) = template
        .trim()
        .strip_prefix("{{")
        .and_then(|rest| rest.strip_suffix("}}"))
    {
        if !inner.contains("{{") && !inner.contains("}}") {
            if let Some(value) = lookup_param(params, inner) {
                return value.clone();
            }
        }
    }
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let key = after[..end].trim();
            if let Some(value) = lookup_param(params, key) {
                match value {
                    Value::String(s) => out.push_str(s),
                    other => out.push_str(&other.to_string()),
                }
            } else {
                out.push_str("{{");
                out.push_str(&after[..end]);
                out.push_str("}}");
            }
            rest = &after[end + 2..];
        } else {
            out.push_str("{{");
            rest = after;
        }
    }
    out.push_str(rest);
    Value::String(out)
}

/// Recursively render `{{param}}` placeholders in a JSON template. Exact
/// placeholders keep the parameter's JSON type; embedded placeholders stringify.
pub fn render_template(template: &Value, params: &Value) -> Value {
    match template {
        Value::String(text) => render_string(text, params),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| render_template(item, params))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), render_template(value, params)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn post_body(config: &Value, params: &Value) -> Value {
    if let Some(body) = params.get("body") {
        if !body.is_null() {
            return normalize_template(body);
        }
    }
    if let Some(template) = params.get("template") {
        if !template.is_null() {
            let normalized = normalize_template(template);
            if !normalized.is_null() {
                return render_template(&normalized, params);
            }
        }
    }
    if let Some(template) = config.get("body_template") {
        if !template.is_null() {
            let normalized = normalize_template(template);
            if !normalized.is_null() {
                return render_template(&normalized, params);
            }
        }
    }
    let mut body = Map::new();
    if let Some(map) = params.as_object() {
        for (key, value) in map {
            if matches!(key.as_str(), "url" | "query" | "template" | "headers") {
                continue;
            }
            body.insert(key.clone(), value.clone());
        }
    }
    Value::Object(body)
}

pub(super) fn build(
    config: &Value,
    _secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let headers = parse_config_headers(config)?;
    match action {
        "test" | "get" => {
            let url = resolve_url(config, params)?;
            let pairs = query_pairs_from_params(params)?;
            let url = append_query_pairs(&url, &pairs)?;
            Ok(empty_request("GET", url, headers))
        }
        "post" => {
            let url = resolve_url(config, params)?;
            let pairs = query_pairs_from_params(params)?;
            let url = append_query_pairs(&url, &pairs)?;
            let body = post_body(config, params);
            Ok(RequestSpec {
                method: "POST".to_string(),
                url,
                headers,
                body: RequestBody::Json(body),
            })
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'webhook'. Available actions: test, post, get."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::render_template;
    use super::*;
    use serde_json::json;

    #[test]
    fn template_rendering_keeps_types_for_exact_placeholders() {
        let template = json!({
            "text": "Deploy {{env}} #{{ build.number }}",
            "count": "{{count}}",
            "nested": ["{{env}}", { "ok": "{{ok}}" }],
            "missing": "{{nope}}"
        });
        let params = json!({
            "env": "prod",
            "count": 3,
            "ok": true,
            "build": { "number": 42 }
        });
        let rendered = render_template(&template, &params);
        assert_eq!(rendered["text"], "Deploy prod #42");
        assert_eq!(rendered["count"], 3);
        assert_eq!(rendered["nested"][0], "prod");
        assert_eq!(rendered["nested"][1]["ok"], true);
        assert_eq!(rendered["missing"], "{{nope}}");
    }

    #[test]
    fn webhook_post_uses_body_template_and_rejects_unsafe_urls() {
        let config = json!({
            "url": "https://hooks.example.com/haru",
            "headers": "{\"X-Team\":\"ops\"}",
            "body_template": "{\"text\":\"Deploy {{env}} finished\",\"count\":\"{{count}}\"}"
        });
        let spec = build(
            &config,
            &SecretMap::new(),
            "post",
            &json!({ "env": "prod", "count": 2 }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://hooks.example.com/haru");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "X-Team" && v == "ops"));
        match spec.body {
            RequestBody::Json(body) => {
                assert_eq!(body["text"], "Deploy prod finished");
                assert_eq!(body["count"], 2);
            }
            other => panic!("expected json body, got {other:?}"),
        }

        let unsafe_config = json!({ "url": "http://127.0.0.1:8080/hook" });
        assert!(build(&unsafe_config, &SecretMap::new(), "get", &json!({})).is_err());
        let metadata_config =
            json!({ "url": "http://169.254.169.254/latest", "allow_private": true });
        assert!(build(&metadata_config, &SecretMap::new(), "get", &json!({})).is_err());
        let local_config = json!({ "url": "http://127.0.0.1:8080/hook", "allow_private": true });
        assert!(build(&local_config, &SecretMap::new(), "get", &json!({})).is_ok());
    }

    #[test]
    fn webhook_get_appends_query_and_ignores_params_body() {
        let config = json!({ "url": "https://hooks.example.com/haru" });
        let spec = build(
            &config,
            &SecretMap::new(),
            "get",
            &json!({ "query": { "a": "1", "b": ["x", "y"] } }),
        )
        .unwrap();
        assert_eq!(spec.method, "GET");
        assert!(spec.url.contains("a=1"));
        assert!(spec.url.contains("b=x"));
        assert!(spec.url.contains("b=y"));
        assert_eq!(spec.body, RequestBody::None);
    }
}
