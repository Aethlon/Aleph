use super::common::*;
use super::{RequestSpec, SecretMap};
use serde_json::{Map, Value};

const BASE: &str = "https://api.notion.com/v1";
const NOTION_VERSION: &str = "2022-06-28";

fn headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), format!("Bearer {token}")),
        ("Notion-Version".to_string(), NOTION_VERSION.to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ]
}

fn insert_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(value) = value {
        map.insert(key.to_string(), serde_json::json!(value.clamp(1, 100)));
    }
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let token = require_secret(secrets, "token", "notion")?;
    let auth = headers(token);
    match action {
        "test" => Ok(empty_request("GET", format!("{BASE}/users/me"), auth)),
        "search" => {
            let mut body = Map::new();
            insert_str(&mut body, "query", param_str(params, &["query", "q"]));
            if let Some(object_type) = param_str(params, &["object_type", "objectType", "filter"]) {
                let normalized = object_type.to_ascii_lowercase();
                if normalized != "page" && normalized != "database" {
                    return Err("Notion search object_type must be 'page' or 'database'.".to_string());
                }
                body.insert(
                    "filter".to_string(),
                    serde_json::json!({ "property": "object", "value": normalized }),
                );
            }
            insert_u64(
                &mut body,
                "page_size",
                param_u64(params, &["page_size", "pageSize"]),
            );
            insert_str(
                &mut body,
                "start_cursor",
                param_str(params, &["start_cursor", "startCursor", "cursor"]),
            );
            Ok(json_body_request(
                "POST",
                format!("{BASE}/search"),
                auth,
                Value::Object(body),
            ))
        }
        "query_database" => {
            let database_id = param_str(params, &["database_id", "databaseId", "id"])
                .or_else(|| config_str(config, "database_id"))
                .ok_or_else(|| {
                    "Notion query_database needs 'database_id' (set it in config or pass database_id in params)."
                        .to_string()
                })?;
            let mut body = Map::new();
            if let Some(filter) = params.get("filter") {
                if !filter.is_null() {
                    if !filter.is_object() {
                        return Err("Notion 'filter' must be a JSON object.".to_string());
                    }
                    body.insert("filter".to_string(), filter.clone());
                }
            }
            insert_u64(
                &mut body,
                "page_size",
                param_u64(params, &["page_size", "pageSize"]),
            );
            insert_str(
                &mut body,
                "start_cursor",
                param_str(params, &["start_cursor", "startCursor", "cursor"]),
            );
            let url = format!("{BASE}/databases/{}/query", encode_segment(&database_id));
            Ok(json_body_request("POST", url, auth, Value::Object(body)))
        }
        "create_page" => {
            let properties = params
                .get("properties")
                .filter(|value| value.is_object())
                .cloned()
                .ok_or_else(|| {
                    "Notion create_page needs a 'properties' JSON object.".to_string()
                })?;
            let database_id = param_str(params, &["database_id", "databaseId"])
                .or_else(|| config_str(config, "database_id"));
            let page_id = param_str(params, &["page_id", "pageId", "parent_page_id"]);
            let parent = if let Some(database_id) = database_id {
                serde_json::json!({ "database_id": database_id })
            } else if let Some(page_id) = page_id {
                serde_json::json!({ "page_id": page_id })
            } else {
                return Err(
                    "Notion create_page needs a parent: set database_id in config or pass database_id/page_id."
                        .to_string(),
                );
            };
            let mut body = Map::new();
            body.insert("parent".to_string(), parent);
            body.insert("properties".to_string(), properties);
            if let Some(children) = params.get("children") {
                if !children.is_null() {
                    if !children.is_array() {
                        return Err("Notion 'children' must be an array of block objects.".to_string());
                    }
                    body.insert("children".to_string(), children.clone());
                }
            }
            Ok(json_body_request(
                "POST",
                format!("{BASE}/pages"),
                auth,
                Value::Object(body),
            ))
        }
        "retrieve_page" => {
            let page_id = require_param(params, &["page_id", "pageId", "id"], "page_id")?;
            let url = format!("{BASE}/pages/{}", encode_segment(&page_id));
            Ok(empty_request("GET", url, auth))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'notion'. Available actions: test, search, query_database, create_page, retrieve_page."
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
        map.insert("token".to_string(), "secret_notion_token".to_string());
        map
    }

    fn body_of(spec: &RequestSpec) -> &Value {
        match &spec.body {
            RequestBody::Json(body) => body,
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn notion_create_page_uses_database_parent_and_version_header() {
        let config = json!({ "database_id": "db-123" });
        let spec = build(
            &config,
            &secret_map(),
            "create_page",
            &json!({ "properties": { "Name": { "title": [] } } }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://api.notion.com/v1/pages");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Notion-Version" && v == "2022-06-28"));
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer secret_notion_token"));
        let body = body_of(&spec);
        assert_eq!(body["parent"]["database_id"], "db-123");
        assert!(body["properties"]["Name"].is_object());
    }

    #[test]
    fn notion_query_database_and_retrieve_page_urls() {
        let config = json!({ "database_id": "db/with space" });
        let query = build(
            &config,
            &secret_map(),
            "query_database",
            &json!({ "page_size": 200 }),
        )
        .unwrap();
        assert_eq!(
            query.url,
            "https://api.notion.com/v1/databases/db%2Fwith%20space/query"
        );
        assert_eq!(body_of(&query)["page_size"], 100);

        let page = build(
            &config,
            &secret_map(),
            "retrieve_page",
            &json!({ "page_id": "page-1" }),
        )
        .unwrap();
        assert_eq!(page.method, "GET");
        assert_eq!(page.url, "https://api.notion.com/v1/pages/page-1");
    }

    #[test]
    fn notion_search_validates_object_type_and_create_page_needs_parent() {
        let config = json!({});
        assert!(build(
            &config,
            &secret_map(),
            "search",
            &json!({ "query": "roadmap", "object_type": "page" })
        )
        .is_ok());
        assert!(build(
            &config,
            &secret_map(),
            "search",
            &json!({ "object_type": "block" })
        )
        .is_err());
        assert!(build(
            &config,
            &secret_map(),
            "create_page",
            &json!({ "properties": {} })
        )
        .is_err());
    }
}
