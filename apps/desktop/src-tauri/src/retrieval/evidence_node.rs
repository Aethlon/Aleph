use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EvidenceKind {
    File,
    Class,
    Struct,
    Enum,
    Interface,
    Trait,
    Implementation,
    Function,
    Method,
    Hook,
    Provider,
    APIEndpoint,
    StateStore,
    Test,
    Configuration,
    Unknown,
}

impl EvidenceKind {
    pub fn from_string(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "file" => EvidenceKind::File,
            "class" => EvidenceKind::Class,
            "struct" => EvidenceKind::Struct,
            "enum" => EvidenceKind::Enum,
            "interface" => EvidenceKind::Interface,
            "trait" => EvidenceKind::Trait,
            "impl" | "implementation" => EvidenceKind::Implementation,
            "function" => EvidenceKind::Function,
            "method" => EvidenceKind::Method,
            "hook" => EvidenceKind::Hook,
            "provider" => EvidenceKind::Provider,
            "api_endpoint" | "apiendpoint" | "route" => EvidenceKind::APIEndpoint,
            "state_store" | "statestore" | "store" => EvidenceKind::StateStore,
            "test" => EvidenceKind::Test,
            "config" | "configuration" => EvidenceKind::Configuration,
            _ => EvidenceKind::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceKind::File => "File",
            EvidenceKind::Class => "Class",
            EvidenceKind::Struct => "Struct",
            EvidenceKind::Enum => "Enum",
            EvidenceKind::Interface => "Interface",
            EvidenceKind::Trait => "Trait",
            EvidenceKind::Implementation => "Implementation",
            EvidenceKind::Function => "Function",
            EvidenceKind::Method => "Method",
            EvidenceKind::Hook => "Hook",
            EvidenceKind::Provider => "Provider",
            EvidenceKind::APIEndpoint => "APIEndpoint",
            EvidenceKind::StateStore => "StateStore",
            EvidenceKind::Test => "Test",
            EvidenceKind::Configuration => "Configuration",
            EvidenceKind::Unknown => "Unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EdgeType {
    Import,
    Call,
    Render,
    Wraps,
    Implements,
    DependsOn,
    Provides,
    Consumes,
    Reads,
    Writes,
    Creates,
    Updates,
    Deletes,
}

impl EdgeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeType::Import => "Import",
            EdgeType::Call => "Call",
            EdgeType::Render => "Render",
            EdgeType::Wraps => "Wraps",
            EdgeType::Implements => "Implements",
            EdgeType::DependsOn => "DependsOn",
            EdgeType::Provides => "Provides",
            EdgeType::Consumes => "Consumes",
            EdgeType::Reads => "Reads",
            EdgeType::Writes => "Writes",
            EdgeType::Creates => "Creates",
            EdgeType::Updates => "Updates",
            EdgeType::Deletes => "Deletes",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceNode {
    pub id: String, // format: "file:path" or "symbol:path:name"
    pub name: String,
    pub kind: EvidenceKind,
    pub file_path: String,
    pub line_start: usize,
    pub line_end: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub importance_score: f32,
    pub content: Option<String>,
    pub provenance: String, // e.g., "R-100" (search provenance ID)
}
