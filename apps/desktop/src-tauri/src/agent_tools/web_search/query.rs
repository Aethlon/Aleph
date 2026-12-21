//! Query analysis: intent detection, search operator parsing, entity/version
//! anchors, and official documentation domain authority hints.

use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    Web,
    Code,
    Paper,
    News,
    Entity,
}

impl QueryIntent {
    pub fn from_mode_hint(mode: Option<&str>) -> Option<Self> {
        match mode?.trim().to_ascii_lowercase().as_str() {
            "web" | "general" => Some(Self::Web),
            "code" | "dev" | "docs" => Some(Self::Code),
            "paper" | "academic" | "research" => Some(Self::Paper),
            "news" | "recent" => Some(Self::News),
            "entity" | "wiki" => Some(Self::Entity),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Code => "code",
            Self::Paper => "paper",
            Self::News => "news",
            Self::Entity => "entity",
        }
    }
}

#[derive(Debug, Clone)]
pub struct QueryPlan {
    pub raw: String,
    /// Search text with web operators (`site:`, `filetype:`, `-site:`) removed for API verticals.
    pub clean_text: String,
    /// Query sent to SERP engines. Leading superlatives ("best", "top 10") are
    /// stripped: keyless engines otherwise answer the adjective and return
    /// dictionary/shop pages instead of the subject.
    pub engine_query: String,
    pub intent: QueryIntent,
    pub site_includes: Vec<String>,
    pub site_excludes: Vec<String>,
    pub filetype: Option<String>,
    pub intitle: Option<String>,
    pub exact_phrases: Vec<String>,
    pub topic_terms: Vec<String>,
    /// Hyphenated compound anchors (e.g. `"b-tree"`, `"zero-copy"`).
    pub compounds: Vec<String>,
    /// Version / year specifiers (e.g. `"5.2"`, `"2026"`).
    pub versions: Vec<String>,
    pub official_hosts: Vec<&'static str>,
}

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from", "how",
    "i", "in", "into", "is", "it", "its", "of", "on", "or", "that", "the", "their", "this", "to",
    "use", "using", "vs", "what", "when", "where", "which", "who", "why", "with", "you", "your",
];

/// Low-signal adjectives that turn a question into a shopping query when they
/// lead it. They are stripped from the SERP query and ignored by ranking, but
/// left in `raw` for display.
const FILLER_WORDS: &[&str] = &[
    "best",
    "top",
    "good",
    "great",
    "ultimate",
    "recommended",
    "fastest",
    "cheapest",
    "easiest",
    "simplest",
    "popular",
    "leading",
    "awesome",
    "modern",
    "coolest",
];

/// Remove leading superlatives/filler so an engine receives the subject, not
/// the adjective. "best rust async runtime 2026" becomes "rust async runtime
/// 2026"; "top 10 rust crates" becomes "rust crates". Keep the original when
/// stripping would leave fewer than two words.
fn strip_leading_filler(text: &str) -> String {
    let mut parts: Vec<&str> = text.split_whitespace().collect();
    let mut changed = false;
    while parts.len() > 2 {
        let head = parts[0].to_ascii_lowercase();
        if head == "the"
            && parts.len() > 3
            && FILLER_WORDS.contains(&parts[1].to_ascii_lowercase().as_str())
        {
            parts.remove(0);
            changed = true;
            continue;
        }
        if FILLER_WORDS.contains(&head.as_str()) {
            parts.remove(0);
            changed = true;
            if parts.len() > 2 && parts[0].chars().all(|c| c.is_ascii_digit()) {
                parts.remove(0);
            }
            continue;
        }
        break;
    }
    if changed {
        parts.join(" ")
    } else {
        text.trim().to_string()
    }
}

const CODE_STRONG: &[&str] = &[
    "stack trace",
    "compile error",
    "syntax error",
    "type error",
    "runtime error",
    "segfault",
    "segmentation fault",
    "null pointer",
    "undefined reference",
    "borrow checker",
    "cargo",
    "rustc",
    "crates.io",
    "npm",
    "pnpm",
    "tsconfig",
    "package.json",
    "cargo.toml",
    "dockerfile",
    "webpack",
    "vite",
    "eslint",
    "vitest",
    "pytest",
    "sqlalchemy",
    "fastapi",
    "tauri",
    "tokio",
    "serde",
    "reqwest",
    "axum",
    "react",
    "nextjs",
    "next.js",
    "tailwind",
    "typescript",
    "javascript",
    "golang",
    "python",
    "rustlang",
    "async",
    "await",
    "mutex",
    "webhook",
    "oauth",
    "jwt",
    "graphql",
    "regex",
    "sql",
    "sqlite",
    "postgres",
    "postgresql",
];

const TECH_TOKENS: &[&str] = &[
    "api",
    "sdk",
    "cli",
    "rust",
    "ts",
    "js",
    "py",
    "go",
    "cpp",
    "c++",
    "java",
    "kotlin",
    "swift",
    "html",
    "css",
    "dom",
    "http",
    "https",
    "tls",
    "ssl",
    "dns",
    "ssh",
    "git",
    "linux",
    "windows",
    "macos",
    "docker",
    "k8s",
    "kubernetes",
    "wasm",
    "webassembly",
    "json",
    "yaml",
    "toml",
    "xml",
    "llvm",
    "gcc",
    "clang",
    "node",
    "nodejs",
    "deno",
    "bun",
    "pip",
    "uv",
    "poetry",
    "conda",
    "database",
    "db",
    "index",
    "query",
    "migration",
    "schema",
    "orm",
    "lsp",
    "mcp",
    "llm",
];

const CODE_ACTION_GATED: &[&str] = &[
    "how to",
    "error",
    "exception",
    "failed",
    "install",
    "configure",
    "setup",
    "debug",
    "fix",
    "parse",
    "build",
    "compile",
    "docs",
    "documentation",
    "reference",
    "example",
    "library",
    "crate",
    "package",
];

const PAPER_TERMS: &[&str] = &[
    "arxiv",
    "paper",
    "research paper",
    "preprint",
    "citation",
    "citations",
    "doi",
    "journal",
    "conference",
    "abstract",
    "proceedings",
    "neurips",
    "icml",
    "iclr",
    "cvpr",
    "acl",
    "emnlp",
    "benchmark study",
    "et al",
];

const NEWS_TERMS: &[&str] = &[
    "latest",
    "breaking",
    "today",
    "yesterday",
    "announced",
    "announcement",
    "released",
    "release notes",
    "changelog",
    "outage",
    "acquired",
    "acquisition",
    "vulnerability",
    "cve-",
];

/// Official documentation domain hints keyed by topic token (`donsetch`-style).
const OFFICIAL_DOMAINS: &[(&str, &[&str])] = &[
    (
        "rust",
        &[
            "blog.rust-lang.org",
            "doc.rust-lang.org",
            "rust-lang.org",
            "docs.rs",
        ],
    ),
    ("cargo", &["doc.rust-lang.org", "crates.io"]),
    ("tokio", &["tokio.rs", "docs.rs"]),
    ("tauri", &["v2.tauri.app", "tauri.app", "docs.rs"]),
    ("serde", &["serde.rs", "docs.rs"]),
    ("reqwest", &["docs.rs"]),
    ("axum", &["docs.rs"]),
    ("typescript", &["typescriptlang.org"]),
    ("javascript", &["developer.mozilla.org", "tc39.es"]),
    ("mdn", &["developer.mozilla.org"]),
    ("react", &["react.dev"]),
    ("nextjs", &["nextjs.org"]),
    ("next.js", &["nextjs.org"]),
    ("vite", &["vite.dev", "vitejs.dev"]),
    ("tailwind", &["tailwindcss.com"]),
    ("python", &["docs.python.org", "python.org"]),
    ("fastapi", &["fastapi.tiangolo.com"]),
    ("sqlalchemy", &["docs.sqlalchemy.org"]),
    ("postgres", &["postgresql.org"]),
    ("postgresql", &["postgresql.org"]),
    ("sqlite", &["sqlite.org"]),
    ("golang", &["go.dev", "pkg.go.dev"]),
    ("go", &["go.dev", "pkg.go.dev"]),
    ("node", &["nodejs.org"]),
    ("nodejs", &["nodejs.org"]),
    ("docker", &["docs.docker.com"]),
    ("kubernetes", &["kubernetes.io"]),
    ("git", &["git-scm.com"]),
    ("openai", &["platform.openai.com", "openai.com"]),
    ("anthropic", &["docs.anthropic.com", "anthropic.com"]),
    ("gemini", &["ai.google.dev"]),
    ("supabase", &["supabase.com"]),
    ("cloudflare", &["developers.cloudflare.com"]),
];

impl QueryPlan {
    pub fn analyze(raw_query: &str, mode_override: Option<&str>) -> Self {
        let raw = raw_query.trim().to_string();
        let mut site_includes = Vec::new();
        let mut site_excludes = Vec::new();
        let mut filetype = None;
        let mut intitle = None;
        let mut clean_parts = Vec::new();
        let mut exact_phrases = Vec::new();

        // Extract quoted phrases first.
        let mut in_quote = false;
        let mut buf = String::new();
        for ch in raw.chars() {
            if ch == '"' {
                if in_quote {
                    let phrase = buf.trim().to_string();
                    if !phrase.is_empty() {
                        exact_phrases.push(phrase);
                    }
                    buf.clear();
                }
                in_quote = !in_quote;
            } else if in_quote {
                buf.push(ch);
            }
        }

        for token in raw.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            if let Some(domain) = lower.strip_prefix("site:") {
                let d = normalize_domain_filter(domain);
                if !d.is_empty() {
                    site_includes.push(d);
                }
            } else if let Some(domain) = lower.strip_prefix("-site:") {
                let d = normalize_domain_filter(domain);
                if !d.is_empty() {
                    site_excludes.push(d);
                }
            } else if let Some(ft) = lower
                .strip_prefix("filetype:")
                .or_else(|| lower.strip_prefix("ext:"))
            {
                let ft = ft.trim_start_matches('.').to_string();
                if !ft.is_empty() {
                    filetype = Some(ft);
                }
            } else if let Some(t) = lower.strip_prefix("intitle:") {
                let clean = t.trim_matches('"').to_string();
                if !clean.is_empty() {
                    clean_parts.push(clean.clone());
                    intitle = Some(clean);
                }
            } else {
                clean_parts.push(token.to_string());
            }
        }

        let clean_text = if clean_parts.is_empty() {
            raw.clone()
        } else {
            clean_parts.join(" ")
        };
        let engine_query = strip_leading_filler(&clean_text);

        let lower_clean = clean_text.to_ascii_lowercase();
        let words: Vec<String> = clean_text
            .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_' && c != '.')
            .filter(|w| !w.is_empty())
            .map(|w| w.trim_matches('.').to_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .collect();

        let mut topic_terms = Vec::new();
        let mut compounds = Vec::new();
        let mut versions = Vec::new();

        for w in &words {
            if w.contains('-') && w.len() >= 3 && w.chars().any(char::is_alphanumeric) {
                if !compounds.contains(w) {
                    compounds.push(w.clone());
                }
            }
            if looks_like_version_or_year(w) && !versions.contains(w) {
                versions.push(w.clone());
            }
            if !STOP_WORDS.contains(&w.as_str())
                && !FILLER_WORDS.contains(&w.as_str())
                && w.chars().any(char::is_alphanumeric)
                && !topic_terms.contains(w)
            {
                topic_terms.push(w.clone());
            }
        }

        let mut official_hosts = Vec::new();
        for w in &words {
            for (key, domains) in OFFICIAL_DOMAINS {
                if w == key {
                    for &d in *domains {
                        if !official_hosts.contains(&d) {
                            official_hosts.push(d);
                        }
                    }
                }
            }
        }

        let intent = QueryIntent::from_mode_hint(mode_override)
            .unwrap_or_else(|| classify_intent(&lower_clean, &words));

        Self {
            raw,
            clean_text,
            engine_query,
            intent,
            site_includes,
            site_excludes,
            filetype,
            intitle,
            exact_phrases,
            topic_terms,
            compounds,
            versions,
            official_hosts,
        }
    }

    /// Checks whether a candidate hit obeys caller-supplied `site:`, `-site:`, `filetype:`, `intitle:`.
    pub fn permits_candidate(&self, title: &str, url: &str) -> bool {
        let Ok(parsed) = Url::parse(url) else {
            return false;
        };
        let host = parsed
            .host_str()
            .unwrap_or("")
            .trim_start_matches("www.")
            .to_ascii_lowercase();

        if !self.site_includes.is_empty()
            && !self
                .site_includes
                .iter()
                .any(|s| host == *s || host.ends_with(&format!(".{s}")))
        {
            return false;
        }
        if self
            .site_excludes
            .iter()
            .any(|s| host == *s || host.ends_with(&format!(".{s}")))
        {
            return false;
        }
        if let Some(ft) = &self.filetype {
            let path_lower = parsed.path().to_ascii_lowercase();
            let q_lower = parsed.query().unwrap_or("").to_ascii_lowercase();
            let suffix = format!(".{ft}");
            if !path_lower.ends_with(&suffix) && !q_lower.contains(&suffix) {
                return false;
            }
        }
        if let Some(t) = &self.intitle {
            if !title.to_ascii_lowercase().contains(t) {
                return false;
            }
        }
        true
    }

    pub fn has_token(&self, token: &str) -> bool {
        let lower = token.to_ascii_lowercase();
        self.topic_terms.iter().any(|t| t == &lower)
            || self.clean_text.to_ascii_lowercase().contains(&lower)
    }

    /// A dotted version (`1.85`, `0.12.9`) is a precise release anchor; a bare
    /// year (`2026`) is not.
    pub fn has_precise_version(&self) -> bool {
        self.versions.iter().any(|v| v.contains('.'))
    }

    /// Version/release questions should query first-party release feeds.
    pub fn wants_release_sources(&self) -> bool {
        self.has_precise_version()
            || self.topic_terms.iter().any(|t| {
                matches!(
                    t.as_str(),
                    "release" | "released" | "releases" | "changelog"
                )
            })
    }
}

fn classify_intent(lower: &str, words: &[String]) -> QueryIntent {
    if PAPER_TERMS
        .iter()
        .any(|p| contains_phrase_or_word(lower, p))
    {
        return QueryIntent::Paper;
    }

    let has_strong_code = CODE_STRONG
        .iter()
        .any(|p| contains_phrase_or_word(lower, p));
    let has_tech_token = words.iter().any(|w| TECH_TOKENS.contains(&w.as_str()));
    let has_code_action = CODE_ACTION_GATED
        .iter()
        .any(|p| contains_phrase_or_word(lower, p));
    let looks_like_symbol = lower.contains("::") || lower.contains("->") || lower.contains("()");

    if has_strong_code || (has_tech_token && has_code_action) || looks_like_symbol {
        return QueryIntent::Code;
    }

    if NEWS_TERMS.iter().any(|p| contains_phrase_or_word(lower, p)) {
        return QueryIntent::News;
    }

    if (1..=4).contains(&words.len())
        && (lower.starts_with("what is ")
            || lower.starts_with("who is ")
            || !lower.contains('?') && words.len() <= 3)
    {
        return QueryIntent::Entity;
    }

    QueryIntent::Web
}

fn contains_phrase_or_word(haystack: &str, needle: &str) -> bool {
    if needle.contains(' ') || needle.contains('.') || needle.contains('-') {
        return haystack.contains(needle);
    }
    haystack
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '+')
        .any(|tok| tok == needle)
}

fn normalize_domain_filter(raw: &str) -> String {
    raw.trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn looks_like_version_or_year(tok: &str) -> bool {
    let bare = tok.trim_start_matches('v');
    if bare.len() == 4
        && bare.chars().all(|c| c.is_ascii_digit())
        && matches!(&bare[..2], "19" | "20")
    {
        return true;
    }
    bare.contains('.')
        && bare.chars().next().is_some_and(|c| c.is_ascii_digit())
        && bare.chars().all(|c| c.is_ascii_digit() || c == '.')
        && bare.len() <= 10
}

/// Tokenizes text cleanly for matching, BM25+, and entity coverage.
pub fn tokenize_terms(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|s| s.trim_matches('-').to_ascii_lowercase())
        .filter(|s| s.len() >= 2 && s.chars().any(char::is_alphanumeric))
        .collect()
}

/// Checks if `term` appears meaningfully inside `text`.
pub fn matches_term(term: &str, text: &str) -> bool {
    let lower_text = text.to_ascii_lowercase();
    if term.contains('-') || term.contains('.') {
        let joined = term.replace('-', "");
        return lower_text.contains(term) || (!joined.is_empty() && lower_text.contains(&joined));
    }
    tokenize_terms(&lower_text)
        .iter()
        .any(|tok| tok == term || (term.len() >= 4 && tok.starts_with(term)))
}
