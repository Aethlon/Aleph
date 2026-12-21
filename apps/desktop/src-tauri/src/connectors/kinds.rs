//! Static metadata for every connector kind: config fields, secret fields and
//! the actions each adapter accepts. This is the single source of truth the
//! Settings UI and the model-facing `connector_list` tool read.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigFieldInfo {
    pub key: String,
    pub label: String,
    pub placeholder: String,
    pub required: bool,
    pub secret: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionParamInfo {
    pub key: String,
    pub description: String,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionInfo {
    pub id: String,
    pub description: String,
    pub params: Vec<ActionParamInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConnectorKindInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub config_fields: Vec<ConfigFieldInfo>,
    pub actions: Vec<ActionInfo>,
}

fn field(key: &str, label: &str, placeholder: &str, required: bool) -> ConfigFieldInfo {
    ConfigFieldInfo {
        key: key.to_string(),
        label: label.to_string(),
        placeholder: placeholder.to_string(),
        required,
        secret: false,
    }
}

fn secret(key: &str, label: &str, placeholder: &str, required: bool) -> ConfigFieldInfo {
    ConfigFieldInfo {
        key: key.to_string(),
        label: label.to_string(),
        placeholder: placeholder.to_string(),
        required,
        secret: true,
    }
}

fn param(key: &str, description: &str, required: bool) -> ActionParamInfo {
    ActionParamInfo {
        key: key.to_string(),
        description: description.to_string(),
        required,
    }
}

fn optional(key: &str, description: &str) -> ActionParamInfo {
    param(key, description, false)
}

fn required(key: &str, description: &str) -> ActionParamInfo {
    param(key, description, true)
}

fn action(id: &str, description: &str, params: Vec<ActionParamInfo>) -> ActionInfo {
    ActionInfo {
        id: id.to_string(),
        description: description.to_string(),
        params,
    }
}

fn test_action() -> ActionInfo {
    action(
        "test",
        "Validate the connector configuration and perform a lightweight authenticated request.",
        Vec::new(),
    )
}

fn repo_override_params() -> Vec<ActionParamInfo> {
    vec![
        optional(
            "owner",
            "Repository owner/org (defaults to connector config owner).",
        ),
        optional(
            "repo",
            "Repository name (defaults to connector config repo).",
        ),
    ]
}

fn all() -> Vec<ConnectorKindInfo> {
    vec![
        ConnectorKindInfo {
            id: "github".to_string(),
            name: "GitHub".to_string(),
            description: "Repositories, issues, pull requests, checks and code search via the GitHub REST API."
                .to_string(),
            config_fields: vec![
                field("owner", "Default owner / org", "octocat", false),
                field("repo", "Default repository", "hello-world", false),
                secret("token", "Personal access token", "ghp_…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "get_repo",
                    "Get repository metadata.",
                    repo_override_params(),
                ),
                action(
                    "list_issues",
                    "List issues in a repository.",
                    vec![
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                        optional("state", "open, closed or all."),
                        optional("labels", "Comma-separated labels filter."),
                        optional("per_page", "Results per page (1-100)."),
                        optional("page", "Page number."),
                    ],
                ),
                action(
                    "create_issue",
                    "Create an issue in a repository.",
                    vec![
                        required("title", "Issue title."),
                        optional("body", "Issue body (Markdown)."),
                        optional("labels", "Array of label names."),
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                    ],
                ),
                action(
                    "list_pull_requests",
                    "List pull requests in a repository.",
                    vec![
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                        optional("state", "open, closed or all."),
                        optional("per_page", "Results per page (1-100)."),
                        optional("page", "Page number."),
                    ],
                ),
                action(
                    "get_pull_request",
                    "Get one pull request by number.",
                    vec![
                        required("number", "Pull request number."),
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                    ],
                ),
                action(
                    "comment_issue",
                    "Comment on an issue or pull request.",
                    vec![
                        required("number", "Issue or pull request number."),
                        required("body", "Comment body (Markdown)."),
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                    ],
                ),
                action(
                    "list_checks",
                    "List check runs for a git ref (branch, tag or SHA).",
                    vec![
                        required("ref", "Git ref to inspect."),
                        optional("owner", "Repository owner override."),
                        optional("repo", "Repository override."),
                    ],
                ),
                action(
                    "search_code",
                    "Search code across GitHub.",
                    vec![
                        required("q", "GitHub code search query."),
                        optional("per_page", "Results per page (1-100)."),
                    ],
                ),
                action(
                    "search_issues",
                    "Search issues and pull requests across GitHub.",
                    vec![
                        required("q", "GitHub issue search query."),
                        optional("per_page", "Results per page (1-100)."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "linear".to_string(),
            name: "Linear".to_string(),
            description: "Issues and projects through Linear's GraphQL API.".to_string(),
            config_fields: vec![
                optional_field(
                    "team_id",
                    "Default team id",
                    "Team UUID (optional)",
                    false,
                ),
                secret("api_key", "Linear API key", "lin_api_…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "list_issues",
                    "List issues, optionally filtered to a team.",
                    vec![
                        optional("team_id", "Team id override."),
                        optional("first", "Page size (1-100, default 25)."),
                        optional("after", "Pagination cursor."),
                    ],
                ),
                action(
                    "create_issue",
                    "Create a Linear issue.",
                    vec![
                        required("title", "Issue title."),
                        optional("team_id", "Team id (defaults to connector config team_id)."),
                        optional("description", "Issue description."),
                        optional("priority", "Priority 0-4."),
                    ],
                ),
                action(
                    "update_issue",
                    "Update title, description, state or priority of an issue.",
                    vec![
                        required("issue_id", "Linear issue id."),
                        optional("title", "New title."),
                        optional("description", "New description."),
                        optional("state_id", "New workflow state id."),
                        optional("priority", "New priority 0-4."),
                    ],
                ),
                action(
                    "list_projects",
                    "List Linear projects.",
                    vec![
                        optional("first", "Page size (1-100, default 25)."),
                        optional("after", "Pagination cursor."),
                    ],
                ),
                action(
                    "graphql",
                    "Run a bounded GraphQL query or mutation against Linear.",
                    vec![
                        required("query", "GraphQL document (max 12,000 characters)."),
                        optional("variables", "JSON object of GraphQL variables."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "notion".to_string(),
            name: "Notion".to_string(),
            description: "Search, query databases, create and retrieve pages via the Notion API."
                .to_string(),
            config_fields: vec![
                optional_field(
                    "database_id",
                    "Default database id",
                    "32-character database id (optional)",
                    false,
                ),
                secret("token", "Internal integration token", "secret_…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "search",
                    "Search pages and databases shared with the integration.",
                    vec![
                        optional("query", "Search text."),
                        optional("object_type", "page or database."),
                        optional("page_size", "Results per page (1-100)."),
                        optional("start_cursor", "Pagination cursor."),
                    ],
                ),
                action(
                    "query_database",
                    "Query a Notion database.",
                    vec![
                        optional("database_id", "Database id (defaults to connector config database_id)."),
                        optional("filter", "Notion filter object."),
                        optional("page_size", "Results per page (1-100)."),
                        optional("start_cursor", "Pagination cursor."),
                    ],
                ),
                action(
                    "create_page",
                    "Create a page in a database or under a parent page.",
                    vec![
                        optional("database_id", "Parent database id."),
                        optional("page_id", "Parent page id."),
                        required("properties", "Notion properties object."),
                        optional("children", "Array of block children."),
                    ],
                ),
                action(
                    "retrieve_page",
                    "Retrieve a Notion page by id.",
                    vec![required("page_id", "Notion page id.")],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "slack".to_string(),
            name: "Slack".to_string(),
            description: "Post messages, list channels and read conversation history via the Slack Web API."
                .to_string(),
            config_fields: vec![
                field("channel", "Default channel", "#general or channel id", false),
                secret("token", "Bot or user OAuth token", "xoxb-…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "post_message",
                    "Post a message to a Slack channel.",
                    vec![
                        optional("channel", "Channel id or name (defaults to connector config channel)."),
                        required("text", "Message text."),
                        optional("blocks", "Slack Block Kit blocks array."),
                        optional("thread_ts", "Thread timestamp for replies."),
                    ],
                ),
                action(
                    "list_channels",
                    "List channels visible to the token.",
                    vec![
                        optional("limit", "Maximum channels to return."),
                        optional("cursor", "Pagination cursor."),
                        optional("types", "Comma-separated channel types."),
                    ],
                ),
                action(
                    "list_messages",
                    "Read conversation history for a channel.",
                    vec![
                        optional("channel", "Channel id (defaults to connector config channel)."),
                        optional("limit", "Maximum messages to return."),
                        optional("oldest", "Oldest timestamp bound."),
                        optional("latest", "Latest timestamp bound."),
                        optional("cursor", "Pagination cursor."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "email".to_string(),
            name: "Email (Resend)".to_string(),
            description: "Send transactional email through the Resend API.".to_string(),
            config_fields: vec![
                field(
                    "from",
                    "From address",
                    "Haru <you@example.com>",
                    true,
                ),
                field("default_to", "Default recipient", "you@example.com", false),
                secret("api_key", "Resend API key", "re_…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "send_email",
                    "Send an email with Resend.",
                    vec![
                        optional("from", "Sender override (defaults to connector config from)."),
                        optional("to", "Recipient address or array (defaults to connector config default_to)."),
                        required("subject", "Email subject."),
                        optional("html", "HTML body (html or text is required)."),
                        optional("text", "Plain-text body (html or text is required)."),
                        optional("cc", "CC address or array."),
                        optional("bcc", "BCC address or array."),
                        optional("reply_to", "Reply-to address."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "sms".to_string(),
            name: "SMS (Twilio)".to_string(),
            description: "Send SMS messages through the Twilio Messages API.".to_string(),
            config_fields: vec![
                field("from_number", "From number", "+15551234567", true),
                secret("account_sid", "Twilio account SID", "AC…", true),
                secret("auth_token", "Twilio auth token", "Auth token", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "send_sms",
                    "Send an SMS message.",
                    vec![
                        required("to", "Destination phone number in E.164 format."),
                        required("body", "Message text."),
                        optional("from", "Sender override (defaults to connector config from_number)."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "webhook".to_string(),
            name: "Webhook".to_string(),
            description: "Send JSON GET/POST requests to an https webhook with optional templated body."
                .to_string(),
            config_fields: vec![
                field("url", "Webhook URL", "https://example.com/hooks/haru", true),
                field(
                    "headers",
                    "Extra headers (JSON object, optional)",
                    "{\"X-Team\":\"ops\"}",
                    false,
                ),
                field(
                    "body_template",
                    "POST body template (JSON, optional)",
                    "{\"text\":\"Deploy {{env}} finished\"}",
                    false,
                ),
            ],
            actions: vec![
                test_action(),
                action(
                    "post",
                    "POST a JSON body; supports {{param}} templating from config body_template or params.template.",
                    vec![
                        optional("body", "Explicit JSON body (overrides template)."),
                        optional("template", "JSON template with {{param}} placeholders."),
                        optional("url", "URL override (must still pass safety checks)."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
                action(
                    "get",
                    "GET the configured webhook URL.",
                    vec![
                        optional("url", "URL override (must still pass safety checks)."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "composio".to_string(),
            name: "Composio".to_string(),
            description: "Execute Composio tools through your own Composio project API key."
                .to_string(),
            config_fields: vec![
                field(
                    "base_url",
                    "API base URL (optional)",
                    "https://backend.composio.dev/api/v3",
                    false,
                ),
                field(
                    "execute_path",
                    "Execute path template (optional)",
                    "/tools/execute/{action_slug}",
                    false,
                ),
                field("user_id", "Default user id (optional)", "user-123", false),
                secret("api_key", "Composio project API key", "comp_…", true),
            ],
            actions: vec![
                test_action(),
                action(
                    "execute",
                    "Execute a Composio tool/action slug with a generic JSON body.",
                    vec![
                        required("action_slug", "Composio tool/action slug (e.g. GITHUB_CREATE_AN_ISSUE)."),
                        optional("arguments", "JSON object passed as arguments."),
                        optional("user_id", "Composio user id (defaults to connector config user_id)."),
                        optional("connected_account_id", "Connected account id to use."),
                        optional("body", "Extra JSON body fields merged into the request."),
                    ],
                ),
            ],
        },
        ConnectorKindInfo {
            id: "http".to_string(),
            name: "HTTP API".to_string(),
            description: "Generic HTTP API client with a base URL, relative paths and optional token/API-key secrets."
                .to_string(),
            config_fields: vec![
                field("base_url", "Base URL", "https://api.example.com", true),
                field(
                    "headers",
                    "Extra headers (JSON object, optional)",
                    "{\"X-Team\":\"ops\"}",
                    false,
                ),
                field(
                    "auth_header",
                    "Bearer auth header name (optional)",
                    "Authorization",
                    false,
                ),
                field(
                    "auth_scheme",
                    "Bearer auth scheme (optional)",
                    "Bearer",
                    false,
                ),
                field(
                    "api_key_header",
                    "API key header name (optional)",
                    "X-API-Key",
                    false,
                ),
            ],
            actions: vec![
                test_action(),
                action(
                    "get",
                    "GET a relative path.",
                    vec![
                        required("path", "Relative path, e.g. /v1/items."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
                action(
                    "post",
                    "POST JSON to a relative path.",
                    vec![
                        required("path", "Relative path, e.g. /v1/items."),
                        optional("body", "JSON request body."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
                action(
                    "put",
                    "PUT JSON to a relative path.",
                    vec![
                        required("path", "Relative path."),
                        optional("body", "JSON request body."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
                action(
                    "patch",
                    "PATCH JSON to a relative path.",
                    vec![
                        required("path", "Relative path."),
                        optional("body", "JSON request body."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
                action(
                    "delete",
                    "DELETE a relative path.",
                    vec![
                        required("path", "Relative path."),
                        optional("query", "JSON object of query parameters."),
                    ],
                ),
            ],
        },
    ]
}

/// Small helper so the linear/notion optional config fields read the same as
/// the rest of the table.
fn optional_field(key: &str, label: &str, placeholder: &str, required: bool) -> ConfigFieldInfo {
    field(key, label, placeholder, required)
}

pub fn connector_kinds() -> Vec<ConnectorKindInfo> {
    all()
}

pub fn find(kind: &str) -> Option<ConnectorKindInfo> {
    let kind = kind.trim().to_ascii_lowercase();
    all().into_iter().find(|info| info.id == kind)
}

pub fn ids() -> Vec<String> {
    all().into_iter().map(|info| info.id).collect()
}

pub fn secret_field_keys(info: &ConnectorKindInfo) -> Vec<String> {
    info.config_fields
        .iter()
        .filter(|field| field.secret)
        .map(|field| field.key.clone())
        .collect()
}

pub fn required_config_keys(info: &ConnectorKindInfo) -> Vec<String> {
    info.config_fields
        .iter()
        .filter(|field| !field.secret && field.required)
        .map(|field| field.key.clone())
        .collect()
}

pub fn action_ids(info: &ConnectorKindInfo) -> Vec<String> {
    info.actions
        .iter()
        .map(|action| action.id.clone())
        .collect()
}
