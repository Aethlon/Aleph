#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EvidencePath {
    pub path_id: String,
    pub nodes: Vec<String>,
    pub proves: String,
}
