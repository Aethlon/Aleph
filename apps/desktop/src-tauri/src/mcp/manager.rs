//! Lifecycle for the MCP servers declared in `~/.haru/mcp.json`.
//!
//! The manager owns one [`McpClient`] per configured server plus the last
//! connection failure for each, so the settings UI can show *why* a server is
//! down instead of a bare "not connected".
//!
//! Hot reload (see [`crate::mcp::watcher`]) goes through [`McpManager::reload_all`],
//! which stops every running server before starting the new configuration - a
//! server whose command changed must not keep running.

use super::client::{McpClient, McpToolSchema};
use anyhow::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

/// stderr lines handed to the settings UI per server.
const LOG_LINES_PER_SERVER: usize = 20;

/// One entry of the `mcpServers` map.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServerConfig {
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

/// The parsed `mcp.json` document.
#[derive(Debug, Serialize, Deserialize, Default)]
pub struct McpConfigFile {
    /// Accepts the spec's `mcpServers` spelling as well as HARU's own key so a
    /// config copied from another client works unchanged.
    #[serde(default, rename = "mcpServers", alias = "mcp_servers")]
    pub mcp_servers: HashMap<String, ServerConfig>,
}

pub struct McpManager {
    pub clients: Mutex<HashMap<String, Arc<McpClient>>>,
    pub config_path: PathBuf,
    /// Last connection failure per server name, cleared on success.
    last_error: Mutex<HashMap<String, String>>,
}

impl Default for McpManager {
    fn default() -> Self {
        Self::new()
    }
}

impl McpManager {
    /// Manager bound to the default `~/.haru/mcp.json`.
    pub fn new() -> Self {
        Self::with_config_path(default_config_path())
    }

    /// Manager bound to an explicit config file (used by tests and by tools
    /// that want a project-local MCP config).
    pub fn with_config_path(config_path: PathBuf) -> Self {
        Self {
            clients: Mutex::new(HashMap::new()),
            config_path,
            last_error: Mutex::new(HashMap::new()),
        }
    }

    /// Directory holding `mcp.json`, created if missing.
    pub fn config_dir(&self) -> Result<PathBuf> {
        let dir = self
            .config_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Start every configured server. A server that fails to start is recorded
    /// and skipped - one broken entry must not take the rest down. Only an
    /// unreadable or malformed config file is an error.
    pub fn load_and_start_all(&self) -> Result<()> {
        let cfg = self.read_config()?;

        {
            let mut errors = self.last_error.lock();
            errors.retain(|name, _| cfg.mcp_servers.contains_key(name));
        }

        let mut names: Vec<String> = cfg.mcp_servers.keys().cloned().collect();
        names.sort();
        for name in names {
            if let Err(e) = self.connect_server(&name, cfg.mcp_servers[&name].clone()) {
                tracing::warn!(server = %name, error = %e, "MCP server failed to start");
            }
        }
        Ok(())
    }

    /// Spawn `command` for `name` and replace whatever was running under that
    /// name. The previous client is stopped first: after an edit the running
    /// process no longer matches the config, and keeping it alive would leak
    /// one process per save.
    fn connect_server(&self, name: &str, server: ServerConfig) -> Result<Arc<McpClient>> {
        self.retire_existing(name);
        let result = if let Some(url) = server.url.as_deref() {
            McpClient::connect_http(name, url, server.headers)
        } else {
            McpClient::spawn(name, &server.command, &server.args, server.env)
        };
        match result {
            Ok(client) => {
                self.clients.lock().insert(name.to_string(), client.clone());
                self.last_error.lock().remove(name);
                Ok(client)
            }
            Err(e) => {
                let message = e.to_string();
                tracing::warn!(server = %name, error = %message, "MCP server connect failed");
                self.last_error.lock().insert(name.to_string(), message);
                Err(e)
            }
        }
    }

    /// Stop and forget the client registered under `name`, if any.
    /// Returns whether there was one.
    pub fn disconnect_server(&self, name: &str) -> bool {
        self.retire_existing(name).is_some()
    }

    pub fn connect_configured(&self, name: &str) -> Result<Arc<McpClient>> {
        let mut config = self.read_config()?;
        let server = config
            .mcp_servers
            .remove(name)
            .ok_or_else(|| anyhow::anyhow!("Server is not in mcp.json."))?;
        self.connect_server(name, server)
    }

    /// Every tool of every *live* server, as `(server, tool)`.
    pub fn list_all_tools(&self) -> Vec<(String, McpToolSchema)> {
        let mut all = Vec::new();
        let guard = self.clients.lock();
        for (server_name, client) in guard.iter() {
            if !client.is_alive() {
                continue;
            }
            let tools = client.tools.lock();
            for t in tools.iter() {
                all.push((server_name.clone(), t.clone()));
            }
        }
        all
    }

    /// Invoke a tool on a connected server.
    pub fn call_tool(&self, server_name: &str, tool_name: &str, arguments: Value) -> Result<Value> {
        let client = {
            let guard = self.clients.lock();
            guard.get(server_name).cloned()
        };
        let client =
            client.ok_or_else(|| anyhow::anyhow!("MCP server '{}' not connected", server_name))?;
        client.call_tool(tool_name, arguments)
    }

    pub fn list_servers(&self) -> Vec<(String, bool)> {
        let guard = self.clients.lock();
        guard.keys().map(|name| (name.clone(), true)).collect()
    }

    /// Settings-UI view: config plus live state, stderr tail, and the last
    /// connection error for every configured (and every stray) server.
    pub fn list_server_details(&self) -> Vec<Value> {
        let mut cfg = self.load_config();
        let errors = self.last_error.lock().clone();
        let guard = self.clients.lock();

        let mut out = Vec::new();
        let mut names: Vec<String> = cfg.mcp_servers.keys().cloned().collect();
        names.sort();
        for name in names {
            // A crashed server is still in the map; ask the process, not the map.
            let connected = guard.get(&name).map(|c| c.is_alive()).unwrap_or(false);
            let tool_count = guard.get(&name).map(|c| c.tools.lock().len()).unwrap_or(0);
            let logs = guard
                .get(&name)
                .map(|c| c.stderr_tail(LOG_LINES_PER_SERVER))
                .unwrap_or_default();
            let scfg = cfg.mcp_servers.remove(&name);
            out.push(serde_json::json!({
                "name": name,
                "command": scfg.as_ref().map(|s| s.command.clone()).unwrap_or_default(),
                "url": scfg.as_ref().and_then(|s| s.url.as_deref()).and_then(|url| reqwest::Url::parse(url).ok())
                    .map(|mut url| { url.set_query(None); url.set_fragment(None); url.to_string() }),
                "args": scfg.as_ref().map(|s| s.args.clone()).unwrap_or_default(),
                "env": {},
                "connected": connected,
                "tool_count": tool_count,
                "error": errors.get(&name).cloned(),
                "logs": logs,
            }));
        }
        for name in guard.keys() {
            if out.iter().any(|v| v["name"] == *name) {
                continue;
            }
            out.push(serde_json::json!({
                "name": name,
                "command": "",
                "args": [],
                "env": {},
                "connected": guard.get(name).map(|c| c.is_alive()).unwrap_or(false),
                "tool_count": guard.get(name).map(|c| c.tools.lock().len()).unwrap_or(0),
                "error": errors.get(name).cloned(),
                "logs": [],
            }));
        }
        out
    }

    /// Last connection failure per server name (empty when everything is up).
    pub fn last_errors(&self) -> HashMap<String, String> {
        self.last_error.lock().clone()
    }

    /// Drop `name` from the config file and stop it if it is running.
    pub fn remove_server(&self, name: &str) -> Result<bool> {
        let mut cfg = self.read_config()?;
        let removed = cfg.mcp_servers.remove(name).is_some();
        if removed || !self.config_path.exists() {
            let pretty = serde_json::to_vec_pretty(&cfg)?;
            crate::fs_ops::atomic_write_internal(&self.config_path, &pretty)
                .map_err(anyhow::Error::msg)?;
        }
        self.retire_existing(name);
        self.last_error.lock().remove(name);
        Ok(removed)
    }

    /// Lenient read: a missing or malformed config behaves as "no servers".
    fn load_config(&self) -> McpConfigFile {
        self.read_config().unwrap_or_default()
    }

    fn read_config(&self) -> Result<McpConfigFile> {
        if !self.config_path.exists() {
            return Ok(McpConfigFile::default());
        }
        let content = fs::read_to_string(&self.config_path)?;
        Ok(serde_json::from_str(&content)?)
    }

    /// Flattened tool list for the settings UI.
    pub fn list_all_tool_details(&self) -> Vec<Value> {
        let guard = self.clients.lock();
        let mut all = Vec::new();
        for (server_name, client) in guard.iter() {
            if !client.is_alive() {
                continue;
            }
            let tools = client.tools.lock();
            for t in tools.iter() {
                all.push(serde_json::json!({
                    "server": server_name,
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.input_schema,
                }));
            }
        }
        all
    }

    /// Stop every running server, then start the current configuration again.
    pub fn reload_all(&self) -> Result<()> {
        let running: Vec<Arc<McpClient>> = self.clients.lock().drain().map(|(_, c)| c).collect();
        let stopped = running.len();
        for client in running {
            client.shutdown();
        }
        tracing::info!(stopped, "MCP servers stopped for reload");
        self.load_and_start_all()
    }

    /// Stop every running server without restarting any. Used at app exit.
    pub fn shutdown_all(&self) {
        let running: Vec<Arc<McpClient>> = self.clients.lock().drain().map(|(_, c)| c).collect();
        let stopped = running.len();
        for client in running {
            client.shutdown();
        }
        tracing::info!(stopped, "MCP servers stopped");
    }

    /// Persist a server entry, then connect it.
    pub fn save_and_connect(
        &self,
        name: &str,
        command: &str,
        args: &[String],
        env: HashMap<String, String>,
    ) -> Result<Arc<McpClient>> {
        self.save_configured(
            name,
            ServerConfig {
                transport: None,
                url: None,
                headers: HashMap::new(),
                command: command.to_string(),
                args: args.to_vec(),
                env,
            },
        )
    }

    pub fn save_configured(&self, name: &str, server: ServerConfig) -> Result<Arc<McpClient>> {
        anyhow::ensure!(
            !name.trim().is_empty() && !name.contains("__"),
            "Enter a server name without a double underscore."
        );
        anyhow::ensure!(
            server.url.is_some() || !server.command.trim().is_empty(),
            "Enter an executable command or MCP URL."
        );
        if let Some(url) = server.url.as_deref() {
            super::http::HttpConnection::parse_endpoint(url)?;
        }
        let mut cfg = self.read_config()?;
        cfg.mcp_servers.insert(name.to_string(), server.clone());

        let pretty = serde_json::to_vec_pretty(&cfg)?;
        crate::fs_ops::atomic_write_internal(&self.config_path, &pretty)
            .map_err(anyhow::Error::msg)?;

        self.connect_server(name, server)
    }

    pub fn add_agent_http(&self, name: &str, url: &str, auth_env: Option<&str>) -> Result<usize> {
        let endpoint = super::http::HttpConnection::parse_endpoint(url)?;
        anyhow::ensure!(
            endpoint.scheme() == "https"
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none(),
            "Agent setup requires an HTTPS URL without embedded credentials."
        );
        anyhow::ensure!(
            !endpoint.query_pairs().any(|(key, _)| matches!(
                key.to_ascii_lowercase().as_str(),
                "access_token"
                    | "token"
                    | "api_key"
                    | "apikey"
                    | "secret"
                    | "password"
                    | "authorization"
            )),
            "Provide credentials through an environment variable rather than the endpoint query."
        );
        anyhow::ensure!(
            !self.read_config()?.mcp_servers.contains_key(name),
            "A server with that name already exists. Manage it in Settings."
        );
        let mut headers = HashMap::new();
        if let Some(variable) = auth_env {
            anyhow::ensure!(
                !variable.is_empty()
                    && variable
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
                "Use the name of an environment variable for authentication."
            );
            headers.insert(
                "Authorization".into(),
                format!("Bearer ${{env:{variable}}}"),
            );
        }
        let client = self.save_configured(
            name,
            ServerConfig {
                transport: Some("http".into()),
                url: Some(url.into()),
                headers,
                command: String::new(),
                args: Vec::new(),
                env: HashMap::new(),
            },
        )?;
        let count = client.tools.lock().len();
        Ok(count)
    }

    /// Remove the client registered under `name` and stop its process.
    fn retire_existing(&self, name: &str) -> Option<Arc<McpClient>> {
        let old = self.clients.lock().remove(name);
        if let Some(client) = &old {
            tracing::debug!(server = %name, pid = ?client.pid(), "stopping previous MCP client");
            client.shutdown();
        }
        old
    }
}

/// `~/.haru/mcp.json`.
pub fn default_config_path() -> PathBuf {
    let home_str = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    let mut home = PathBuf::from(home_str);
    home.push(".haru");
    home.push("mcp.json");
    home
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);

    /// Self-cleaning temp directory - no `tempfile` dev-dependency needed.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("haru-mcp-{}-{}-{}", tag, std::process::id(), n));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir must be creatable");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }

        fn config_path(&self) -> PathBuf {
            self.0.join("mcp.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample_config_json() -> String {
        serde_json::json!({
            "mcp_servers": {
                "filesystem": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
                    "env": { "ROOT": "/tmp" }
                },
                "memory": { "command": "uvx", "args": ["mcp-server-memory"] }
            }
        })
        .to_string()
    }

    fn manager_with(tag: &str, body: &str) -> (TempDir, McpManager) {
        let dir = TempDir::new(tag);
        if !body.is_empty() {
            fs::write(dir.config_path(), body).expect("config must be writable");
        }
        let mgr = McpManager::with_config_path(dir.config_path());
        (dir, mgr)
    }

    #[test]
    fn config_round_trips_through_json() {
        let cfg: McpConfigFile = serde_json::from_str(&sample_config_json()).unwrap();
        assert_eq!(cfg.mcp_servers.len(), 2);

        let fs_server = &cfg.mcp_servers["filesystem"];
        assert_eq!(fs_server.command, "npx");
        assert_eq!(fs_server.args.len(), 3);
        assert_eq!(fs_server.env.get("ROOT").map(String::as_str), Some("/tmp"));

        let encoded = serde_json::to_string_pretty(&cfg).unwrap();
        let decoded: McpConfigFile = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.mcp_servers["memory"], cfg.mcp_servers["memory"]);
        assert_eq!(decoded.mcp_servers["filesystem"], *fs_server);
    }

    #[test]
    fn accepts_the_spec_camel_case_key() {
        let json = r#"{"mcpServers":{"x":{"command":"node"}}}"#;
        let cfg: McpConfigFile = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.mcp_servers["x"].command, "node");
    }

    #[test]
    fn missing_args_and_env_default_to_empty() {
        let cfg: McpConfigFile =
            serde_json::from_str(r#"{"mcp_servers":{"x":{"command":"node"}}}"#).unwrap();
        let x = &cfg.mcp_servers["x"];
        assert!(x.args.is_empty());
        assert!(x.env.is_empty());
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let json = r#"{"mcp_servers":{"x":{"command":"node","cwd":"/tmp"}},"extra":1}"#;
        let cfg: McpConfigFile = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.mcp_servers.len(), 1);
    }

    #[test]
    fn default_config_path_is_haru_mcp_json() {
        let path = default_config_path();
        assert!(
            path.ends_with(PathBuf::from(".haru").join("mcp.json")),
            "{:?}",
            path
        );
    }

    #[test]
    fn start_without_a_config_file_is_a_noop() {
        let (_dir, mgr) = manager_with("missing-config", "");
        mgr.load_and_start_all().expect("no config is not an error");
        assert!(mgr.list_server_details().is_empty());
        assert!(mgr.last_errors().is_empty());
    }

    #[test]
    fn a_broken_server_is_recorded_and_does_not_stop_the_others() {
        let json = r#"{"mcp_servers":{
            "broken":{"command":"haru-mcp-no-such-binary-4f2c"},
            "fine":{"command":"haru-mcp-no-such-binary-4f2c"}
        }}"#;
        let (_dir, mgr) = manager_with("broken-server", json);
        mgr.load_and_start_all()
            .expect("per-server failures are tolerated");

        let errors = mgr.last_errors();
        assert!(errors.contains_key("broken"), "{:?}", errors);
        assert!(errors.contains_key("fine"), "{:?}", errors);

        let details = mgr.list_server_details();
        assert_eq!(details.len(), 2);
        for d in details {
            assert_eq!(d["connected"], false);
            assert!(!d["error"].as_str().unwrap_or_default().is_empty());
        }
    }

    #[test]
    fn malformed_config_is_an_error_not_an_empty_one() {
        let (_dir, mgr) = manager_with("malformed", "{ not json");
        assert!(mgr.load_and_start_all().is_err());
        // The lenient reader still degrades to "no servers" for the UI.
        assert!(mgr.list_server_details().is_empty());
    }

    #[test]
    fn disconnecting_an_unknown_server_reports_false() {
        let (_dir, mgr) = manager_with("disconnect-miss", "");
        assert!(!mgr.disconnect_server("nope"));
    }

    #[test]
    fn remove_server_reports_a_miss_and_still_writes_valid_json() {
        let (dir, mgr) = manager_with("remove-miss", "");
        assert!(!mgr.remove_server("nope").unwrap());

        let content = fs::read_to_string(dir.config_path()).expect("config is created");
        let cfg: McpConfigFile = serde_json::from_str(&content).unwrap();
        assert!(cfg.mcp_servers.is_empty());
    }

    #[test]
    fn remove_server_drops_the_entry_from_the_config() {
        let (_dir, mgr) = manager_with("remove-hit", &sample_config_json());
        assert!(mgr.remove_server("memory").unwrap());
        assert!(!mgr.remove_server("memory").unwrap());

        let details = mgr.list_server_details();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0]["name"], "filesystem");
    }

    #[test]
    fn list_server_details_reports_the_configured_shape() {
        let (_dir, mgr) = manager_with("details", &sample_config_json());
        let details = mgr.list_server_details();
        assert_eq!(details.len(), 2);

        let fs_server = details.iter().find(|d| d["name"] == "filesystem").unwrap();
        assert_eq!(fs_server["command"], "npx");
        assert_eq!(fs_server["args"].as_array().unwrap().len(), 3);
        assert_eq!(fs_server["connected"], false);
        assert_eq!(fs_server["tool_count"], 0);
        assert!(fs_server["logs"].as_array().unwrap().is_empty());
        assert!(fs_server["error"].is_null());

        // memory has no env key in the file; it still serializes as {}.
        let memory = details.iter().find(|d| d["name"] == "memory").unwrap();
        assert_eq!(memory["env"], serde_json::json!({}));
    }

    #[test]
    fn config_dir_is_created_on_demand() {
        let dir = TempDir::new("config-dir");
        let nested = dir.path().join("nested").join("deeper").join("mcp.json");
        let mgr = McpManager::with_config_path(nested.clone());
        assert!(mgr.config_dir().is_ok());
        assert!(nested.parent().unwrap().is_dir());
    }
}
