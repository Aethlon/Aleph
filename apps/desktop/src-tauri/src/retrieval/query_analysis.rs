use std::collections::HashSet;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub enum TaskType {
    Explain,
    Search,
    Navigate,
    Edit,
    Refactor,
    Create,
    Debug,
    Test,
    Review,
    Validation,
}

impl TaskType {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskType::Explain => "Explain",
            TaskType::Search => "Search",
            TaskType::Navigate => "Navigate",
            TaskType::Edit => "Edit",
            TaskType::Refactor => "Refactor",
            TaskType::Create => "Create",
            TaskType::Debug => "Debug",
            TaskType::Test => "Test",
            TaskType::Review => "Review",
            TaskType::Validation => "Validation",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QueryAnalysisResult {
    pub task_type: TaskType,
    pub symbol_terms: Vec<String>,
    pub concept_terms: Vec<String>,
    pub file_terms: Vec<String>,
    pub path_terms: Vec<String>,
    pub noise_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryEntity {
    Symbol,
    Concept,
    File,
    Path,
    Noise,
}

pub fn analyze_query(query: &str) -> QueryAnalysisResult {
    let query_lower = query.to_lowercase();
    let words: Vec<&str> = query_lower.split_whitespace().collect();

    // 1. Classify TaskType
    let task_type = if words.iter().any(|&w| {
        [
            "explain",
            "how",
            "what",
            "why",
            "understand",
            "clarify",
            "describe",
        ]
        .contains(&w)
    }) {
        TaskType::Explain
    } else if words
        .iter()
        .any(|&w| ["find", "search", "locate", "where", "lookup"].contains(&w))
    {
        TaskType::Search
    } else if words.iter().any(|&w| {
        [
            "navigate",
            "goto",
            "jump",
            "go",
            "import",
            "definition",
            "reference",
        ]
        .contains(&w)
    }) {
        TaskType::Navigate
    } else if words.iter().any(|&w| {
        [
            "debug",
            "error",
            "crash",
            "bug",
            "fail",
            "warning",
            "exception",
            "broken",
            "panic",
            "logs",
        ]
        .contains(&w)
    }) {
        TaskType::Debug
    } else if words.iter().any(|&w| {
        [
            "refactor",
            "rewrite",
            "simplify",
            "clean",
            "structure",
            "cleanup",
        ]
        .contains(&w)
    }) {
        TaskType::Refactor
    } else if words.iter().any(|&w| {
        [
            "create",
            "build",
            "generate",
            "add",
            "implement",
            "make",
            "new",
        ]
        .contains(&w)
    }) {
        TaskType::Create
    } else if words
        .iter()
        .any(|&w| ["edit", "modify", "change", "update", "patch", "fix"].contains(&w))
    {
        TaskType::Edit
    } else if words.iter().any(|&w| {
        [
            "test", "spec", "jest", "vitest", "assert", "mock", "expect", "coverage",
        ]
        .contains(&w)
    }) {
        TaskType::Test
    } else if words.iter().any(|&w| {
        [
            "review", "audit", "analyse", "analyze", "check", "verify", "lint",
        ]
        .contains(&w)
    }) {
        TaskType::Review
    } else if words.iter().any(|&w| {
        [
            "validate",
            "validation",
            "compiles",
            "builds",
            "correctness",
            "prove",
        ]
        .contains(&w)
    }) {
        TaskType::Validation
    } else {
        if words.len() <= 3 {
            TaskType::Search
        } else {
            TaskType::Explain
        }
    };

    // 2. Perform Entity Classification
    let mut symbol_set = HashSet::new();
    let mut concept_set = HashSet::new();
    let mut file_set = HashSet::new();
    let mut path_set = HashSet::new();
    let mut noise_set = HashSet::new();

    let concept_keywords = [
        "auth",
        "login",
        "signin",
        "signup",
        "logout",
        "session",
        "token",
        "jwt",
        "credential",
        "auth_provider",
        "middleware",
        "db",
        "database",
        "sql",
        "sqlite",
        "query",
        "connection",
        "transaction",
        "pool",
        "table",
        "schema",
        "rusqlite",
        "state",
        "store",
        "zustand",
        "redux",
        "context",
        "reducer",
        "usecontext",
        "usestate",
        "css",
        "style",
        "theme",
        "color",
        "tailwind",
        "layout",
        "flex",
        "grid",
        "border",
        "padding",
        "test",
        "spec",
        "jest",
        "vitest",
        "mock",
        "assert",
        "expect",
        "unit",
        "coverage",
        "route",
        "endpoint",
        "controller",
        "handler",
        "api",
        "path",
        "router",
        "url",
        "render",
        "import",
        "export",
        "config",
        "settings",
        "option",
        "env",
        "configuration",
        "setup",
        "dotenv",
        "file",
        "fs",
        "path",
        "read",
        "write",
        "directory",
        "folder",
        "walkdir",
        "index",
        "search",
        "retrieve",
        "rank",
        "match",
        "retrieval",
        "git",
        "branch",
        "commit",
        "push",
        "pull",
        "diff",
        "repo",
        "repository",
        "checkout",
        "stage",
        "unstage",
        "call",
        "reference",
        "render",
        "use",
        "get",
        "set",
    ];

    let file_extensions = [
        "ts", "tsx", "rs", "js", "jsx", "json", "toml", "lock", "md", "yaml", "yml", "css", "html",
    ];

    for word in query.split_whitespace() {
        let clean_word = word.trim_matches(|c: char| {
            !c.is_alphanumeric()
                && c != '_'
                && c != '-'
                && c != '.'
                && c != '<'
                && c != '>'
                && c != '/'
                && c != '\\'
        });
        if clean_word.is_empty() {
            continue;
        }

        let word_lower = clean_word.to_lowercase();

        // Classification Priority:
        // A. Path (contains / or \)
        // B. File (ends with known extension or has dot and is file-like)
        // C. Concept (matches known programming concepts)
        // D. Symbol (CamelCase, snake_case, component tags, or capitalized identifiers)
        // E. Noise (everything else)

        let entity = if clean_word.contains('/') || clean_word.contains('\\') {
            QueryEntity::Path
        } else if file_extensions
            .iter()
            .any(|ext| word_lower.ends_with(&format!(".{}", ext)))
            || (clean_word.contains('.') && clean_word.len() > 3)
        {
            QueryEntity::File
        } else if concept_keywords.contains(&word_lower.as_str()) {
            QueryEntity::Concept
        } else {
            let is_camel = clean_word
                .chars()
                .next()
                .map(|c| c.is_uppercase())
                .unwrap_or(false)
                && clean_word.chars().any(|c| c.is_lowercase());
            let is_mixed_case = clean_word.chars().any(|c| c.is_uppercase())
                && clean_word.chars().any(|c| c.is_lowercase());
            let is_snake = clean_word.contains('_');
            let is_component = clean_word.starts_with('<') || clean_word.ends_with('>');
            let is_capitalized = clean_word
                .chars()
                .next()
                .map(|c| c.is_uppercase())
                .unwrap_or(false);

            if is_camel || is_mixed_case || is_snake || is_component || is_capitalized {
                QueryEntity::Symbol
            } else {
                QueryEntity::Noise
            }
        };

        match entity {
            QueryEntity::Path => {
                path_set.insert(clean_word.to_string());
            }
            QueryEntity::File => {
                file_set.insert(clean_word.to_string());
            }
            QueryEntity::Concept => {
                concept_set.insert(word_lower);
            }
            QueryEntity::Symbol => {
                symbol_set.insert(clean_word.to_string());
            }
            QueryEntity::Noise => {
                noise_set.insert(word_lower);
            }
        }
    }

    // Include synonyms as concepts if concepts matched
    let mut expanded_concepts = concept_set.clone();
    let expansion_groups = vec![
        vec![
            "auth",
            "login",
            "signin",
            "signup",
            "logout",
            "session",
            "token",
            "jwt",
            "credential",
            "auth_provider",
            "middleware",
        ],
        vec![
            "db",
            "database",
            "sql",
            "sqlite",
            "query",
            "connection",
            "transaction",
            "pool",
            "table",
            "schema",
            "rusqlite",
        ],
        vec![
            "state",
            "store",
            "zustand",
            "redux",
            "context",
            "reducer",
            "usecontext",
            "usestate",
        ],
        vec![
            "test", "spec", "jest", "vitest", "mock", "assert", "expect", "unit", "coverage",
        ],
        vec![
            "route",
            "endpoint",
            "controller",
            "handler",
            "api",
            "path",
            "router",
            "url",
        ],
    ];

    for group in expansion_groups {
        if group.iter().any(|term| concept_set.contains(*term)) {
            for term in group {
                expanded_concepts.insert(term.to_string());
            }
        }
    }

    QueryAnalysisResult {
        task_type,
        symbol_terms: symbol_set.into_iter().collect(),
        concept_terms: expanded_concepts.into_iter().collect(),
        file_terms: file_set.into_iter().collect(),
        path_terms: path_set.into_iter().collect(),
        noise_terms: noise_set.into_iter().collect(),
    }
}
