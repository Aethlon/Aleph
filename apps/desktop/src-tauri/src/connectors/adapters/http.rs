use super::common::*;
use super::{RequestSpec, SecretMap};
use crate::connectors::net::validate_url;
use serde_json::Value;

fn allow_private(config: &Value) -> bool {
    config_bool(config, "allow_private").unwrap_or(false)
}

fn base_url(config: &Value) -> Result<String, String> {
    let raw = config_str(config, "base_url")
        .ok_or_else(|| "HTTP connector needs a 'base_url' in config.".to_string())?;
    let parsed = validate_url(&raw, allow_private(config))?;
    Ok(parsed.to_string().trim_end_matches('/').to_string())
}

fn headers(config: &Value, secrets: &SecretMap) -> Result<Vec<(String, String)>, String> {
    let mut out = parse_config_headers(config)?;
    if let Some(token) = secrets
        .get("token")
        .filter(|value| !value.trim().is_empty())
    {
        let header =
            config_str(config, "auth_header").unwrap_or_else(|| "Authorization".to_string());
        let scheme = config_str(config, "auth_scheme").unwrap_or_else(|| "Bearer".to_string());
        if header.contains('\r')
            || header.contains('\n')
            || scheme.contains('\r')
            || scheme.contains('\n')
        {
            return Err("HTTP connector auth header/scheme contains a newline.".to_string());
        }
        let value = if scheme.trim().is_empty() {
            token.trim().to_string()
        } else {
            format!("{} {}", scheme.trim(), token.trim())
        };
        out.push((header, value));
    }
    if let Some(api_key) = secrets
        .get("api_key")
        .filter(|value| !value.trim().is_empty())
    {
        let header =
            config_str(config, "api_key_header").unwrap_or_else(|| "X-API-Key".to_string());
        if header.contains('\r') || header.contains('\n') {
            return Err("HTTP connector api_key_header contains a newline.".to_string());
        }
        out.push((header, api_key.trim().to_string()));
    }
    Ok(out)
}

fn relative_url(config: &Value, params: &Value, action: &str) -> Result<String, String> {
    let base = base_url(config)?;
    let raw_path = require_param(params, &["path"], "path")?;
    if raw_path.contains("://")
        || raw_path.starts_with("//")
        || raw_path.starts_with('\\')
        || raw_path.contains('\\')
        || raw_path.chars().any(|c| c.is_control())
    {
        return Err(
            "HTTP connector 'path' must be a relative path under the configured base_url."
                .to_string(),
        );
    }
    if raw_path.contains("..") {
        return Err("HTTP connector 'path' must not contain '..'.".to_string());
    }
    let path = if raw_path.starts_with('/') {
        raw_path
    } else {
        format!("/{raw_path}")
    };
    let url = format!("{base}{path}");
    let pairs = query_pairs_from_params(params)?;
    let url = append_query_pairs(&url, &pairs)?;
    validate_url(&url, allow_private(config))?;
    if action == "get"
        || action == "delete"
        || action == "post"
        || action == "put"
        || action == "patch"
    {
        Ok(url)
    } else {
        Err(format!("Unsupported HTTP action '{action}'."))
    }
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let auth = headers(config, secrets)?;
    match action {
        "test" => {
            let base = base_url(config)?;
            validate_url(&base, allow_private(config))?;
            Ok(empty_request("GET", base, auth))
        }
        "get" => {
            let url = relative_url(config, params, "get")?;
            Ok(empty_request("GET", url, auth))
        }
        "delete" => {
            let url = relative_url(config, params, "delete")?;
            Ok(empty_request("DELETE", url, auth))
        }
        "post" | "put" | "patch" => {
            let url = relative_url(config, params, action)?;
            let body = params
                .get("body")
                .filter(|value| !value.is_null())
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            Ok(json_body_request(
                &action.to_ascii_uppercase(),
                url,
                auth,
                body,
            ))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'http'. Available actions: test, get, post, put, patch, delete."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::adapters::RequestBody;
    use serde_json::json;

    fn secret_map(pairs: &[(&str, &str)]) -> SecretMap {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn http_get_and_post_use_base_url_and_optional_secrets() {
        let config = json!({
            "base_url": "https://api.example.com/v1",
            "headers": { "X-Team": "ops" }
        });
        let secrets = secret_map(&[("token", "tok_secret"), ("api_key", "key_secret")]);
        let get = build(
            &config,
            &secrets,
            "get",
            &json!({ "path": "items", "query": { "limit": 5 } }),
        )
        .unwrap();
        assert_eq!(get.method, "GET");
        assert_eq!(get.url, "https://api.example.com/v1/items?limit=5");
        assert!(get.headers.iter().any(|(k, v)| k == "X-Team" && v == "ops"));
        assert!(get
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer tok_secret"));
        assert!(get
            .headers
            .iter()
            .any(|(k, v)| k == "X-API-Key" && v == "key_secret"));

        let post = build(
            &config,
            &secrets,
            "post",
            &json!({ "path": "/items", "body": { "name": "widget" } }),
        )
        .unwrap();
        assert_eq!(post.method, "POST");
        assert_eq!(post.url, "https://api.example.com/v1/items");
        match post.body {
            RequestBody::Json(body) => assert_eq!(body["name"], "widget"),
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn http_rejects_absolute_paths_and_unsafe_base_urls() {
        let config = json!({ "base_url": "https://api.example.com" });
        for path in [
            "https://evil.example/x",
            "//evil.example/x",
            "http://127.0.0.1/x",
            "../admin",
            "/a\\b",
        ] {
            assert!(
                build(&config, &SecretMap::new(), "get", &json!({ "path": path })).is_err(),
                "path {path} should be rejected"
            );
        }
        assert!(build(
            &json!({ "base_url": "http://127.0.0.1:9000" }),
            &SecretMap::new(),
            "test",
            &json!({})
        )
        .is_err());
        assert!(build(
            &json!({ "base_url": "http://127.0.0.1:9000", "allow_private": true }),
            &SecretMap::new(),
            "get",
            &json!({ "path": "/health" })
        )
        .is_ok());
        assert!(build(
            &json!({ "base_url": "http://169.254.169.254", "allow_private": true }),
            &SecretMap::new(),
            "test",
            &json!({})
        )
        .is_err());
    }

    #[test]
    fn http_auth_header_and_scheme_are_configurable() {
        let config = json!({
            "base_url": "https://api.example.com",
            "auth_header": "X-Auth",
            "auth_scheme": "Token",
            "api_key_header": "X-Key"
        });
        let secrets = secret_map(&[("token", "abc12345"), ("api_key", "def67890")]);
        let spec = build(&config, &secrets, "delete", &json!({ "path": "/items/1" })).unwrap();
        assert_eq!(spec.method, "DELETE");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "X-Auth" && v == "Token abc12345"));
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "X-Key" && v == "def67890"));
    }
}
