//! Shared helpers for connector request builders.

use super::{RequestBody, RequestSpec, SecretMap};
use serde_json::{Map, Value};

pub(super) fn config_str(config: &Value, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(|value| match value {
            Value::String(s) => Some(s.trim().to_string()),
            _ => None,
        })
        .filter(|s| !s.is_empty())
}

pub(super) fn config_bool(config: &Value, key: &str) -> Option<bool> {
    config.get(key).and_then(|value| match value {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

pub(super) fn param_str(params: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(value) = params.get(*key) {
            match value {
                Value::String(s) => {
                    let s = s.trim();
                    if !s.is_empty() {
                        return Some(s.to_string());
                    }
                }
                Value::Number(n) => return Some(n.to_string()),
                Value::Bool(b) => return Some(b.to_string()),
                _ => {}
            }
        }
    }
    None
}

pub(super) fn require_param(params: &Value, keys: &[&str], label: &str) -> Result<String, String> {
    param_str(params, keys).ok_or_else(|| format!("Missing required parameter '{label}'."))
}

pub(super) fn param_u64(params: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(value) = params.get(*key) else {
            continue;
        };
        match value {
            Value::Number(n) => {
                if let Some(u) = n.as_u64() {
                    return Some(u);
                }
                if let Some(i) = n.as_i64() {
                    if i >= 0 {
                        return Some(i as u64);
                    }
                }
            }
            Value::String(s) => {
                if let Ok(u) = s.trim().parse::<u64>() {
                    return Some(u);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn param_i64(params: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(value) = params.get(*key) else {
            continue;
        };
        match value {
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    return Some(i);
                }
            }
            Value::String(s) => {
                if let Ok(i) = s.trim().parse::<i64>() {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn require_u64(params: &Value, keys: &[&str], label: &str) -> Result<u64, String> {
    let value = param_u64(params, keys)
        .ok_or_else(|| format!("Missing required numeric parameter '{label}'."))?;
    if value == 0 {
        return Err(format!("Parameter '{label}' must be greater than zero."));
    }
    Ok(value)
}

pub(super) fn require_secret<'a>(
    secrets: &'a SecretMap,
    field: &str,
    kind: &str,
) -> Result<&'a str, String> {
    secrets
        .get(field)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "Connector kind '{kind}' is missing required secret '{field}'. Add it in Settings → Connectors."
            )
        })
}

pub(super) fn encode_segment(value: &str) -> String {
    urlencoding::encode(value.trim()).into_owned()
}

pub(super) fn join_url(base: &str, path: &str) -> String {
    if path.starts_with('/') {
        format!("{}{}", base.trim_end_matches('/'), path)
    } else {
        format!("{}/{}", base.trim_end_matches('/'), path)
    }
}

pub(super) fn append_query_pairs(url: &str, pairs: &[(String, String)]) -> Result<String, String> {
    if pairs.is_empty() {
        return Ok(url.to_string());
    }
    let mut parsed = url::Url::parse(url).map_err(|_| format!("Invalid URL '{url}'."))?;
    {
        let mut query = parsed.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    Ok(parsed.to_string())
}

pub(super) fn query_pairs_from_params(params: &Value) -> Result<Vec<(String, String)>, String> {
    let Some(query) = params.get("query") else {
        return Ok(Vec::new());
    };
    if query.is_null() {
        return Ok(Vec::new());
    }
    let Some(map) = query.as_object() else {
        return Err("'query' must be a JSON object.".to_string());
    };
    let mut pairs = Vec::new();
    for (key, value) in map {
        match value {
            Value::Null => {}
            Value::String(s) => pairs.push((key.clone(), s.clone())),
            Value::Number(n) => pairs.push((key.clone(), n.to_string())),
            Value::Bool(b) => pairs.push((key.clone(), b.to_string())),
            Value::Array(items) => {
                for item in items {
                    match item {
                        Value::String(s) => pairs.push((key.clone(), s.clone())),
                        Value::Number(n) => pairs.push((key.clone(), n.to_string())),
                        Value::Bool(b) => pairs.push((key.clone(), b.to_string())),
                        _ => {
                            return Err(format!(
                                "Query parameter '{key}' contains a non-scalar value."
                            ))
                        }
                    }
                }
            }
            Value::Object(_) => {
                return Err(format!(
                    "Query parameter '{key}' must be a scalar or array of scalars."
                ))
            }
        }
    }
    Ok(pairs)
}

pub(super) fn push_opt_str(pairs: &mut Vec<(String, String)>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        if !value.trim().is_empty() {
            pairs.push((key.to_string(), value));
        }
    }
}

pub(super) fn push_opt_u64(pairs: &mut Vec<(String, String)>, key: &str, value: Option<u64>) {
    if let Some(value) = value {
        pairs.push((key.to_string(), value.to_string()));
    }
}

pub(super) fn parse_config_headers(config: &Value) -> Result<Vec<(String, String)>, String> {
    let Some(raw) = config.get("headers") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let parsed = match raw {
        Value::String(s) if s.trim().is_empty() => return Ok(Vec::new()),
        Value::String(s) => serde_json::from_str::<Value>(s).map_err(|_| {
            "'headers' must be a JSON object of header names to values.".to_string()
        })?,
        other => other.clone(),
    };
    let Some(map) = parsed.as_object() else {
        return Err("'headers' must be a JSON object of header names to values.".to_string());
    };
    let mut out = Vec::new();
    for (key, value) in map {
        let name = key.trim();
        if name.is_empty()
            || name
                .chars()
                .any(|c| c.is_control() || c == ':' || c.is_whitespace())
        {
            return Err(format!("Header name '{key}' is invalid."));
        }
        let Some(value) = value.as_str() else {
            return Err(format!("Header '{key}' must have a string value."));
        };
        if value.contains('\r') || value.contains('\n') {
            return Err(format!("Header '{key}' contains a newline."));
        }
        let lower = name.to_ascii_lowercase();
        if lower == "authorization"
            || lower == "cookie"
            || lower == "api-key"
            || lower == "x-api-key"
            || lower.contains("token")
            || lower.contains("secret")
        {
            return Err(format!(
                "Header '{key}' looks like a credential. Store credentials in the connector's secrets instead of config headers."
            ));
        }
        out.push((name.to_string(), value.to_string()));
    }
    Ok(out)
}

pub(super) fn json_body_request(
    method: &str,
    url: String,
    headers: Vec<(String, String)>,
    body: Value,
) -> RequestSpec {
    RequestSpec {
        method: method.to_string(),
        url,
        headers,
        body: RequestBody::Json(body),
    }
}

pub(super) fn empty_request(
    method: &str,
    url: String,
    headers: Vec<(String, String)>,
) -> RequestSpec {
    RequestSpec {
        method: method.to_string(),
        url,
        headers,
        body: RequestBody::None,
    }
}

pub(super) fn insert_str(map: &mut Map<String, Value>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        if !value.trim().is_empty() {
            map.insert(key.to_string(), Value::String(value));
        }
    }
}

pub(super) fn string_or_array_value(value: &Value, label: &str) -> Result<Value, String> {
    match value {
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return Err(format!("'{label}' cannot be empty."));
            }
            Ok(Value::String(s.to_string()))
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(format!("'{label}' must be a string or array of strings."));
                };
                let s = s.trim();
                if !s.is_empty() {
                    out.push(Value::String(s.to_string()));
                }
            }
            if out.is_empty() {
                return Err(format!("'{label}' cannot be empty."));
            }
            Ok(Value::Array(out))
        }
        _ => Err(format!("'{label}' must be a string or array of strings.")),
    }
}

pub(super) fn string_array_value(value: &Value, label: &str) -> Result<Vec<String>, String> {
    match value {
        Value::String(s) => {
            let items: Vec<String> = s
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect();
            if items.is_empty() {
                return Err(format!("'{label}' cannot be empty."));
            }
            Ok(items)
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(format!("'{label}' must be a string or array of strings."));
                };
                let s = s.trim();
                if !s.is_empty() {
                    out.push(s.to_string());
                }
            }
            if out.is_empty() {
                return Err(format!("'{label}' cannot be empty."));
            }
            Ok(out)
        }
        _ => Err(format!("'{label}' must be a string or array of strings.")),
    }
}
