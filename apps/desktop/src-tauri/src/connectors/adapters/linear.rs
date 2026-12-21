use super::common::*;
use super::{RequestSpec, SecretMap};
use serde_json::{json, Map, Value};

const ENDPOINT: &str = "https://api.linear.app/graphql";
const MAX_GRAPHQL_CHARS: usize = 12_000;

fn headers(api_key: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), api_key.to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
        ("User-Agent".to_string(), "Haru-Connectors".to_string()),
    ]
}

fn graphql_request(api_key: &str, query: &str, variables: Option<Value>) -> RequestSpec {
    let mut body = Map::new();
    body.insert("query".to_string(), Value::String(query.to_string()));
    if let Some(variables) = variables {
        if !variables.is_null() {
            body.insert("variables".to_string(), variables);
        }
    }
    json_body_request(
        "POST",
        ENDPOINT.to_string(),
        headers(api_key),
        Value::Object(body),
    )
}

fn first_page(params: &Value) -> u64 {
    param_u64(params, &["first", "limit", "per_page"])
        .unwrap_or(25)
        .clamp(1, 100)
}

pub(super) fn build(
    config: &Value,
    secrets: &SecretMap,
    action: &str,
    params: &Value,
) -> Result<RequestSpec, String> {
    let api_key = require_secret(secrets, "api_key", "linear")?;
    match action {
        "test" => Ok(graphql_request(
            api_key,
            "query HaruViewer { viewer { id name email } }",
            None,
        )),
        "list_issues" => {
            let first = first_page(params);
            let after = param_str(params, &["after", "cursor"]);
            let team_id = param_str(params, &["team_id", "teamId"])
                .or_else(|| config_str(config, "team_id"));
            let mut variables = Map::new();
            variables.insert("first".to_string(), json!(first));
            insert_str(&mut variables, "after", after);
            let query = if let Some(team_id) = team_id {
                variables.insert("teamId".to_string(), Value::String(team_id));
                "query HaruIssues($first: Int!, $after: String, $teamId: ID) {
                   issues(first: $first, after: $after, filter: { team: { id: { eq: $teamId } } }) {
                     nodes { id identifier title description url priority createdAt updatedAt state { id name type } team { id key name } assignee { id name email } }
                     pageInfo { hasNextPage endCursor }
                   }
                 }"
            } else {
                "query HaruIssues($first: Int!, $after: String) {
                   issues(first: $first, after: $after) {
                     nodes { id identifier title description url priority createdAt updatedAt state { id name type } team { id key name } assignee { id name email } }
                     pageInfo { hasNextPage endCursor }
                   }
                 }"
            };
            Ok(graphql_request(
                api_key,
                query,
                Some(Value::Object(variables)),
            ))
        }
        "create_issue" => {
            let title = require_param(params, &["title"], "title")?;
            let team_id = param_str(params, &["team_id", "teamId"])
                .or_else(|| config_str(config, "team_id"))
                .ok_or_else(|| {
                    "Linear create_issue needs 'team_id' (set it in config or pass team_id in params)."
                        .to_string()
                })?;
            let mut input = Map::new();
            input.insert("teamId".to_string(), Value::String(team_id));
            input.insert("title".to_string(), Value::String(title));
            insert_str(
                &mut input,
                "description",
                param_str(params, &["description", "body"]),
            );
            if let Some(priority) = param_i64(params, &["priority"]) {
                input.insert("priority".to_string(), json!(priority));
            }
            let query = "mutation HaruIssueCreate($input: IssueCreateInput!) {
               issueCreate(input: $input) {
                 success
                 issue { id identifier title description url priority state { id name } team { id key } }
               }
             }";
            Ok(graphql_request(
                api_key,
                query,
                Some(json!({ "input": Value::Object(input) })),
            ))
        }
        "update_issue" => {
            let issue_id = require_param(params, &["issue_id", "issueId", "id"], "issue_id")?;
            let mut input = Map::new();
            insert_str(&mut input, "title", param_str(params, &["title"]));
            insert_str(
                &mut input,
                "description",
                param_str(params, &["description", "body"]),
            );
            insert_str(
                &mut input,
                "stateId",
                param_str(params, &["state_id", "stateId"]),
            );
            if let Some(priority) = param_i64(params, &["priority"]) {
                input.insert("priority".to_string(), json!(priority));
            }
            if input.is_empty() {
                return Err(
                    "Linear update_issue needs at least one of title, description, state_id or priority."
                        .to_string(),
                );
            }
            let query = "mutation HaruIssueUpdate($id: String!, $input: IssueUpdateInput!) {
               issueUpdate(id: $id, input: $input) {
                 success
                 issue { id identifier title description url priority state { id name } }
               }
             }";
            Ok(graphql_request(
                api_key,
                query,
                Some(json!({ "id": issue_id, "input": Value::Object(input) })),
            ))
        }
        "list_projects" => {
            let first = first_page(params);
            let after = param_str(params, &["after", "cursor"]);
            let mut variables = Map::new();
            variables.insert("first".to_string(), json!(first));
            insert_str(&mut variables, "after", after);
            let query = "query HaruProjects($first: Int!, $after: String) {
               projects(first: $first, after: $after) {
                 nodes { id name description state url progress }
                 pageInfo { hasNextPage endCursor }
               }
             }";
            Ok(graphql_request(
                api_key,
                query,
                Some(Value::Object(variables)),
            ))
        }
        "graphql" => {
            let query = require_param(params, &["query"], "query")?;
            if query.chars().count() > MAX_GRAPHQL_CHARS {
                return Err(format!(
                    "Linear graphql query is too long ({} characters; limit {MAX_GRAPHQL_CHARS}).",
                    query.chars().count()
                ));
            }
            let variables = match params.get("variables") {
                Some(Value::Null) | None => None,
                Some(Value::Object(_)) => params.get("variables").cloned(),
                Some(_) => return Err("'variables' must be a JSON object.".to_string()),
            };
            Ok(graphql_request(api_key, &query, variables))
        }
        other => Err(format!(
            "Unknown action '{other}' for connector kind 'linear'. Available actions: test, list_issues, create_issue, update_issue, list_projects, graphql."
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
        map.insert("api_key".to_string(), "lin_api_test".to_string());
        map
    }

    fn body_of(spec: &RequestSpec) -> &Value {
        match &spec.body {
            RequestBody::Json(body) => body,
            other => panic!("expected json body, got {other:?}"),
        }
    }

    #[test]
    fn linear_create_issue_uses_config_team_and_mutation_variables() {
        let config = json!({ "team_id": "team-123" });
        let spec = build(
            &config,
            &secret_map(),
            "create_issue",
            &json!({ "title": "Fix build", "priority": 2 }),
        )
        .unwrap();
        assert_eq!(spec.method, "POST");
        assert_eq!(spec.url, "https://api.linear.app/graphql");
        assert!(spec
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "lin_api_test"));
        let body = body_of(&spec);
        assert!(body["query"].as_str().unwrap().contains("issueCreate"));
        assert_eq!(body["variables"]["input"]["teamId"], "team-123");
        assert_eq!(body["variables"]["input"]["title"], "Fix build");
        assert_eq!(body["variables"]["input"]["priority"], 2);
    }

    #[test]
    fn linear_list_issues_filters_by_team_and_update_requires_a_field() {
        let config = json!({ "team_id": "team-1" });
        let list = build(
            &config,
            &secret_map(),
            "list_issues",
            &json!({ "limit": 10 }),
        )
        .unwrap();
        let body = body_of(&list);
        assert!(body["query"].as_str().unwrap().contains("filter"));
        assert_eq!(body["variables"]["teamId"], "team-1");
        assert_eq!(body["variables"]["first"], 10);

        let err = build(
            &config,
            &secret_map(),
            "update_issue",
            &json!({ "issue_id": "iss-1" }),
        )
        .unwrap_err();
        assert!(err.contains("at least one"));
    }

    #[test]
    fn linear_graphql_is_bounded_and_validates_variables() {
        let config = json!({});
        let ok = build(
            &config,
            &secret_map(),
            "graphql",
            &json!({ "query": "{ viewer { id } }", "variables": { "a": 1 } }),
        )
        .unwrap();
        assert_eq!(body_of(&ok)["variables"]["a"], 1);
        let huge = "q".repeat(MAX_GRAPHQL_CHARS + 1);
        assert!(build(&config, &secret_map(), "graphql", &json!({ "query": huge })).is_err());
        assert!(build(
            &config,
            &secret_map(),
            "graphql",
            &json!({ "query": "{ viewer { id } }", "variables": [1] })
        )
        .is_err());
    }
}
