//! Keyless first-party JSON and Atom verticals routed by query intent,
//! plus optional non-blocking BYOK augmentation if API keys are already set.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;

use super::engines::{RawHit, SourceOutcome, SourceResult};
use super::html;
use super::query::{QueryIntent, QueryPlan};

const STACKEXCHANGE_FILTER: &str = "!T.hvPg9V1MIOeLCRH7WlQGxp-JkkGy";
const VERTICAL_WEIGHT: f64 = 0.65;
/// Official release feeds answer "when did X ship" far more reliably than a
/// general SERP, so they get a first-party weight without outranking consensus.
const RELEASE_WEIGHT: f64 = 0.92;

/// Products whose release feed can be resolved from a query token. The list is
/// deliberately small: a wrong repo guess is worse than no vertical.
const RELEASE_REPOS: &[(&str, &str)] = &[
    ("rust", "rust-lang/rust"),
    ("cargo", "rust-lang/cargo"),
    ("tokio", "tokio-rs/tokio"),
    ("tauri", "tauri-apps/tauri"),
    ("serde", "serde-rs/serde"),
    ("reqwest", "seanmonstar/reqwest"),
    ("axum", "tokio-rs/axum"),
    ("node", "nodejs/node"),
    ("typescript", "microsoft/TypeScript"),
    ("vite", "vitejs/vite"),
    ("react", "facebook/react"),
    ("nextjs", "vercel/next.js"),
    ("python", "python/cpython"),
    ("go", "golang/go"),
    ("docker", "moby/moby"),
];

fn release_repo(plan: &QueryPlan) -> Option<&'static str> {
    RELEASE_REPOS
        .iter()
        .find(|(key, _)| plan.has_token(key))
        .map(|(_, repo)| *repo)
}

static REST_UNTIL: Lazy<Mutex<HashMap<&'static str, Instant>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn is_resting(vertical: &'static str) -> bool {
    let mut guard = REST_UNTIL.lock();
    if let Some(&until) = guard.get(vertical) {
        if Instant::now() < until {
            return true;
        }
        guard.remove(vertical);
    }
    false
}

fn record_rest(vertical: &'static str, duration: Duration) {
    REST_UNTIL
        .lock()
        .insert(vertical, Instant::now() + duration);
}

/// Selects relevant keyless verticals for this query without noisy over-fan-out.
pub fn select_verticals(plan: &QueryPlan) -> Vec<&'static str> {
    if !plan.site_includes.is_empty() {
        // Explicit `site:` scoping belongs to web SERP engines unless matching that host.
        return Vec::new();
    }
    let mut out = Vec::new();
    match plan.intent {
        QueryIntent::Code => {
            out.push("stackexchange");
            out.push("github");
            out.push("hn");
            if looks_web_platform(plan) {
                out.push("mdn");
            }
            if looks_rust_crate(plan) {
                out.push("crates");
            }
            if looks_npm_pkg(plan) {
                out.push("npm");
            }
        }
        QueryIntent::Paper => {
            out.push("arxiv");
            out.push("openalex");
            out.push("wikipedia");
        }
        QueryIntent::News => {
            out.push("hn");
            out.push("wikipedia");
        }
        QueryIntent::Entity => {
            out.push("wikipedia");
            out.push("hn");
        }
        QueryIntent::Web => {
            out.push("wikipedia");
            if looks_web_platform(plan) {
                out.push("mdn");
            }
            if plan.topic_terms.len() <= 4 {
                out.push("hn");
            }
            // "Best async runtime" is a web-shaped question whose answers are
            // repositories. Skip it for release queries, which have their own
            // official feed.
            if !plan.wants_release_sources()
                && looks_technical_discovery(plan)
                && github_repo_query(plan).is_some()
            {
                out.push("github");
            }
        }
    }
    // Release questions may classify as any intent (a bare "rust 1.85" is an
    // entity), so add the release feed after the intent-specific set.
    if plan.wants_release_sources() && release_repo(plan).is_some() {
        out.push("github_releases");
    }
    out
}

fn looks_web_platform(plan: &QueryPlan) -> bool {
    const WEB_TOKENS: &[&str] = &[
        "css",
        "html",
        "dom",
        "javascript",
        "js",
        "typescript",
        "ts",
        "fetch",
        "canvas",
        "svg",
        "aria",
        "webrtc",
        "websocket",
        "indexeddb",
        "localstorage",
        "serviceworker",
        "mdn",
    ];
    WEB_TOKENS.iter().any(|t| plan.has_token(t))
}

fn looks_rust_crate(plan: &QueryPlan) -> bool {
    plan.has_token("rust")
        || plan.has_token("crate")
        || plan.has_token("crates")
        || plan.has_token("cargo")
        || plan.has_token("tokio")
        || plan.has_token("serde")
        || plan.has_token("tauri")
}

/// Strip bare four-digit years from a discovery query. GitHub treats `2026`
/// as a token and returns obscure repos that merely mention it; the year is a
/// freshness wish, not part of the subject.
fn strip_query_years(text: &str) -> String {
    let kept: Vec<&str> = text
        .split_whitespace()
        .filter(|w| {
            !(w.len() == 4
                && w.chars().all(|c| c.is_ascii_digit())
                && (w.starts_with("19") || w.starts_with("20")))
        })
        .collect();
    if kept.is_empty() {
        text.trim().to_string()
    } else {
        kept.join(" ")
    }
}

/// Repository-discovery query for GitHub search. Returns `None` when the query
/// is an error lookup or not repository-shaped, so the caller can fall back to
/// the issue search.
fn github_repo_query(plan: &QueryPlan) -> Option<String> {
    let text = strip_query_years(&plan.engine_query);
    let lower = text.to_ascii_lowercase();
    if [
        "error",
        "exception",
        "failed",
        "bug",
        "crash",
        "panic",
        "cannot",
        "undefined",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return None;
    }
    let words = lower.split_whitespace().count();
    let repoish = [
        "library",
        "crate",
        "framework",
        "plugin",
        "sdk",
        "cli",
        "tool",
        "extension",
        "runtime",
        "engine",
        "database",
        "async",
    ]
    .iter()
    .any(|s| lower.contains(s))
        || words <= 4;
    if !repoish {
        return None;
    }
    let mut query = text;
    if lower.contains("rust") {
        query.push_str(" language:rust");
    }
    Some(query)
}

/// Web-intent discovery queries still benefit from repository results, but a
/// general "best restaurants" query should not pay for a GitHub round-trip.
fn looks_technical_discovery(plan: &QueryPlan) -> bool {
    [
        "rust",
        "async",
        "runtime",
        "library",
        "framework",
        "database",
        "crate",
        "sdk",
        "api",
        "cli",
        "engine",
    ]
    .iter()
    .any(|t| plan.has_token(*t))
}

fn looks_npm_pkg(plan: &QueryPlan) -> bool {
    plan.has_token("npm")
        || plan.has_token("node")
        || plan.has_token("nodejs")
        || plan.has_token("react")
        || plan.has_token("vite")
        || plan.has_token("nextjs")
        || plan.has_token("typescript")
}

pub fn build_vertical_url(vertical: &'static str, plan: &QueryPlan) -> Option<String> {
    let text = match &plan.intitle {
        Some(t) => format!("{} {t}", plan.engine_query).trim().to_string(),
        None => plan.engine_query.clone(),
    };
    let encoded: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    let topic_text = strip_question_framing(&text);
    let topic_encoded: String =
        url::form_urlencoded::byte_serialize(topic_text.as_bytes()).collect();
    match vertical {
        "wikipedia" => Some(format!(
            "https://en.wikipedia.org/w/api.php?action=query&generator=search&gsrsearch={topic_encoded}&gsrlimit=5&gsrnamespace=0&prop=extracts%7Cinfo&inprop=url&exintro=1&explaintext=1&exchars=1000&exlimit=5&format=json&formatversion=2"
        )),
        "hn" => Some(format!(
            "https://hn.algolia.com/api/v1/search?query={topic_encoded}&tags=story&hitsPerPage=5"
        )),
        "stackexchange" => Some(format!(
            "https://api.stackexchange.com/2.3/search/advanced?order=desc&sort=relevance&q={encoded}&site=stackoverflow&pagesize=5&filter={STACKEXCHANGE_FILTER}"
        )),
        "mdn" => Some(format!(
            "https://developer.mozilla.org/api/v1/search?q={encoded}"
        )),
        "github" => {
            if let Some(repo_query) = github_repo_query(plan) {
                let q: String =
                    url::form_urlencoded::byte_serialize(repo_query.as_bytes()).collect();
                return Some(format!(
                    "https://api.github.com/search/repositories?q={q}&sort=stars&order=desc&per_page=6"
                ));
            }
            let lower = text.to_ascii_lowercase();
            let errorish = [
                "error", "exception", "failed", "bug", "crash", "panic", "cannot", "undefined",
            ]
            .iter()
            .any(|s| lower.contains(s));
            if !errorish {
                return None;
            }
            Some(format!(
                "https://api.github.com/search/issues?q={encoded}&per_page=5"
            ))
        }
        "github_releases" => {
            let repo = release_repo(plan)?;
            // 100 covers old minors (Rust 1.85 is far behind the newest tag)
            // without paginating; the parser discards the heavy release bodies.
            Some(format!(
                "https://api.github.com/repos/{repo}/releases?per_page=100"
            ))
        }
        "crates" => {
            let pkg = package_terms(&text)?;
            let q: String = url::form_urlencoded::byte_serialize(pkg.as_bytes()).collect();
            Some(format!("https://crates.io/api/v1/crates?q={q}&per_page=5"))
        }
        "npm" => {
            let pkg = package_terms(&text)?;
            let q: String = url::form_urlencoded::byte_serialize(pkg.as_bytes()).collect();
            Some(format!(
                "https://registry.npmjs.org/-/v1/search?text={q}&size=5"
            ))
        }
        "arxiv" => {
            let clean_paper = strip_paper_framing(&text);
            let q: String = url::form_urlencoded::byte_serialize(clean_paper.as_bytes()).collect();
            Some(format!(
                "https://export.arxiv.org/api/query?search_query=all:{q}&max_results=5&sortBy=relevance"
            ))
        }
        "openalex" => {
            let clean_paper = strip_paper_framing(&text);
            let q: String = url::form_urlencoded::byte_serialize(clean_paper.as_bytes()).collect();
            Some(format!(
                "https://api.openalex.org/works?search={q}&per-page=5&select=id,doi,title,publication_year,cited_by_count,primary_location"
            ))
        }
        _ => None,
    }
}

fn strip_paper_framing(raw: &str) -> String {
    const NOISE: &[&str] = &["arxiv", "paper", "preprint", "research", "study"];
    let kept: Vec<&str> = raw
        .split_whitespace()
        .filter(|w| !NOISE.contains(&w.to_ascii_lowercase().as_str()))
        .collect();
    if kept.is_empty() {
        raw.trim().to_string()
    } else {
        kept.join(" ")
    }
}

fn strip_question_framing(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    for prefix in [
        "what is a ",
        "what is an ",
        "what is the ",
        "what is ",
        "what are ",
        "who is ",
        "who was ",
        "define ",
        "explain ",
    ] {
        if lower.starts_with(prefix) {
            let rest = raw.trim()[prefix.len()..].trim().trim_end_matches('?');
            if !rest.is_empty() {
                return rest.to_string();
            }
        }
    }
    raw.trim().trim_end_matches('?').to_string()
}

fn package_terms(raw: &str) -> Option<String> {
    const NOISE: &[&str] = &[
        "rust",
        "crate",
        "crates",
        "cargo",
        "npm",
        "node",
        "nodejs",
        "package",
        "library",
        "install",
        "how",
        "to",
        "best",
        "alternative",
    ];
    let kept: Vec<&str> = raw
        .split_whitespace()
        .filter(|w| !NOISE.contains(&w.to_ascii_lowercase().as_str()))
        .collect();
    let out = if kept.is_empty() {
        raw.trim().to_string()
    } else {
        kept.join(" ")
    };
    (!out.is_empty()).then_some(out)
}

pub async fn run_vertical(
    client: &reqwest::Client,
    vertical: &'static str,
    plan: &QueryPlan,
) -> SourceResult {
    let weight = match vertical {
        "github_releases" => RELEASE_WEIGHT,
        "github" if github_repo_query(plan).is_some() => 0.95,
        _ => VERTICAL_WEIGHT,
    };
    if is_resting(vertical) {
        return SourceResult {
            source: vertical.to_string(),
            is_vertical: true,
            weight,
            outcome: SourceOutcome::Empty,
            hits: Vec::new(),
        };
    }

    let Some(url) = build_vertical_url(vertical, plan) else {
        return SourceResult {
            source: vertical.to_string(),
            is_vertical: true,
            weight,
            outcome: SourceOutcome::Empty,
            hits: Vec::new(),
        };
    };

    let mut req = client.get(&url).timeout(Duration::from_millis(2600));
    if vertical.starts_with("github") {
        req = req.header("Accept", "application/vnd.github+json");
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            let t = token.trim();
            if !t.is_empty() {
                req = req.header("Authorization", format!("Bearer {t}"));
            }
        }
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(_) => {
            return SourceResult {
                source: vertical.to_string(),
                is_vertical: true,
                weight,
                outcome: SourceOutcome::Failed,
                hits: Vec::new(),
            };
        }
    };

    let status = resp.status();
    if status.as_u16() == 429 || status.as_u16() == 403 {
        let retry_secs = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(600);
        record_rest(vertical, Duration::from_secs(retry_secs.clamp(30, 3600)));
        return SourceResult {
            source: vertical.to_string(),
            is_vertical: true,
            weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    }

    if !status.is_success() {
        return SourceResult {
            source: vertical.to_string(),
            is_vertical: true,
            weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    }

    let Ok(raw_bytes) = resp.bytes().await else {
        return SourceResult {
            source: vertical.to_string(),
            is_vertical: true,
            weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    };
    let body = html::decode_body_bytes(&raw_bytes);

    if vertical == "stackexchange" {
        if let Ok(v) = serde_json::from_str::<Value>(&body) {
            if let Some(backoff) = v["backoff"].as_u64().filter(|n| *n > 0) {
                record_rest("stackexchange", Duration::from_secs(backoff));
            }
            if v["quota_remaining"].as_u64() == Some(0) || v.get("error_id").is_some() {
                record_rest("stackexchange", Duration::from_secs(1800));
            }
        }
    }

    let mut hits = parse_vertical_body(vertical, &body);
    if vertical == "github" && github_repo_query(plan).is_some() && !hits.is_empty() {
        // Keep discovery results on-topic: "rust async runtime" must mention
        // async and runtime, not merely be a Rust repository.
        let required: Vec<&str> = ["async", "runtime", "framework", "database", "cli", "sdk"]
            .into_iter()
            .filter(|token| plan.topic_terms.iter().any(|term| term.as_str() == *token))
            .collect();
        if !required.is_empty() {
            hits.retain(|hit| {
                let haystack = format!("{} {}", hit.title, hit.snippet).to_ascii_lowercase();
                required.iter().all(|token| haystack.contains(*token))
            });
        }
    }
    if vertical == "github_releases" && plan.has_precise_version() {
        let precise: Vec<String> = plan
            .versions
            .iter()
            .filter(|v| v.contains('.'))
            .cloned()
            .collect();
        if !precise.is_empty() {
            hits.retain(|h| {
                let haystack = format!("{} {}", h.title, h.url).to_ascii_lowercase();
                precise
                    .iter()
                    .any(|v| haystack.contains(&v.to_ascii_lowercase()))
            });
            // "1.85" matches both 1.85.0 and 1.85.1. The base release is the
            // one with the "when did X ship" answer, so prefer it. RRF uses
            // `RawHit.rank`, so the new order has to be written back or the
            // original GitHub order still wins.
            hits.sort_by_key(|h| preferred_release_rank(h, &precise));
            for (idx, hit) in hits.iter_mut().enumerate() {
                hit.rank = idx;
            }
        }
    }
    hits.retain(|h| plan.permits_candidate(&h.title, &h.url));

    SourceResult {
        source: vertical.to_string(),
        is_vertical: true,
        weight,
        outcome: if hits.is_empty() {
            SourceOutcome::Empty
        } else {
            SourceOutcome::Ok
        },
        hits,
    }
}

pub fn parse_vertical_body(vertical: &str, body: &str) -> Vec<RawHit> {
    if vertical == "arxiv" {
        return parse_arxiv(body);
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    match vertical {
        "wikipedia" => parse_wikipedia(&v),
        "stackexchange" => parse_stackexchange(&v),
        "hn" => parse_hn(&v),
        "github" => parse_github(&v),
        "github_releases" => parse_github_releases(&v),
        "mdn" => parse_mdn(&v),
        "crates" => parse_crates(&v),
        "npm" => parse_npm(&v),
        "openalex" => parse_openalex(&v),
        _ => Vec::new(),
    }
}

fn parse_wikipedia(v: &Value) -> Vec<RawHit> {
    if let Some(pages) = v["query"]["pages"].as_array() {
        let mut sorted: Vec<&Value> = pages
            .iter()
            .filter(|p| {
                !p["missing"].as_bool().unwrap_or(false) && !p["invalid"].as_bool().unwrap_or(false)
            })
            .collect();
        sorted.sort_by_key(|p| p["index"].as_i64().unwrap_or(i64::MAX));
        return sorted
            .into_iter()
            .take(5)
            .enumerate()
            .filter_map(|(rank, page)| {
                let title = page["title"].as_str()?.trim().to_string();
                let url = page["fullurl"].as_str()?.to_string();
                if title.is_empty() || !url.starts_with("http") {
                    return None;
                }
                let extract = page["extract"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(RawHit {
                    title,
                    url,
                    snippet: extract,
                    rank,
                    published: None,
                })
            })
            .collect();
    }
    Vec::new()
}

fn parse_stackexchange(v: &Value) -> Vec<RawHit> {
    let Some(items) = v["items"].as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, item)| {
            let title = html::decode_entities(item["title"].as_str()?);
            let url = item["link"].as_str()?.to_string();
            let score = item["score"].as_i64().unwrap_or(0);
            let count = item["answer_count"].as_u64().unwrap_or(0);
            let accepted_id = item["accepted_answer_id"].as_u64();
            let accepted = |a: &Value| {
                a["is_accepted"].as_bool() == Some(true)
                    || accepted_id.is_some_and(|id| a["answer_id"].as_u64() == Some(id))
            };
            let best_answer = item["answers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["body"].as_str().is_some_and(|s| !s.trim().is_empty()))
                .filter(|a| accepted(a) || a["score"].as_i64().unwrap_or(0) >= 0)
                .max_by_key(|a| (accepted(a), a["score"].as_i64().unwrap_or(0)));

            let snippet = best_answer
                .and_then(|a| {
                    let body_html = a["body"].as_str()?;
                    let text = html::strip_html_tags(body_html);
                    if text.is_empty() {
                        return None;
                    }
                    let label = if accepted(a) {
                        "Accepted answer"
                    } else {
                        "Top answer"
                    };
                    let body_trim: String = text.chars().take(360).collect();
                    Some(format!("{label}: {body_trim}"))
                })
                .unwrap_or_else(|| {
                    format!(
                        "Stack Overflow: score {score}, {count} answers{}",
                        if accepted_id.is_some() {
                            ", accepted answer"
                        } else {
                            ""
                        }
                    )
                });

            Some(RawHit {
                title,
                url,
                snippet,
                rank,
                published: None,
            })
        })
        .collect()
}

fn parse_hn(v: &Value) -> Vec<RawHit> {
    let Some(hits) = v["hits"].as_array() else {
        return Vec::new();
    };
    hits.iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let url = it["url"].as_str().or(it["story_url"].as_str())?.to_string();
            let title = it["title"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() || !url.starts_with("http") {
                return None;
            }
            let points = it["points"].as_i64().unwrap_or(0);
            let comments = it["num_comments"].as_i64().unwrap_or(0);
            let published = it["created_at"].as_str().and_then(html::parse_date_iso);
            Some(RawHit {
                title,
                url,
                snippet: format!("Hacker News discussion: {points} points, {comments} comments"),
                rank,
                published,
            })
        })
        .collect()
}

fn parse_github(v: &Value) -> Vec<RawHit> {
    let Some(items) = v["items"].as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let url = it["html_url"].as_str()?.to_string();
            if !url.starts_with("http") {
                return None;
            }
            if it["stargazers_count"].is_number() {
                let title = it["full_name"].as_str()?.to_string();
                let stars = it["stargazers_count"].as_i64().unwrap_or(0);
                let lang = it["language"].as_str().unwrap_or("");
                let desc = it["description"].as_str().unwrap_or("").trim();
                let lang_tag = if lang.is_empty() {
                    String::new()
                } else {
                    format!(" [{lang}]")
                };
                let published = it["updated_at"].as_str().and_then(html::parse_date_iso);
                Some(RawHit {
                    title,
                    url,
                    snippet: format!("{desc} (GitHub ★{stars}{lang_tag})")
                        .trim()
                        .to_string(),
                    rank,
                    published,
                })
            } else {
                let repo = it["repository_url"]
                    .as_str()
                    .unwrap_or("")
                    .replace("https://api.github.com/repos/", "");
                let issue_title = it["title"].as_str().unwrap_or("");
                let state = it["state"].as_str().unwrap_or("open");
                let body_excerpt: String = it["body"]
                    .as_str()
                    .unwrap_or("")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(220)
                    .collect();
                let snippet = if body_excerpt.is_empty() {
                    format!("GitHub issue ({state})")
                } else {
                    format!("GitHub issue ({state}): {body_excerpt}")
                };
                let published = it["created_at"].as_str().and_then(html::parse_date_iso);
                Some(RawHit {
                    title: if repo.is_empty() {
                        issue_title.to_string()
                    } else {
                        format!("{repo}: {issue_title}")
                    },
                    url,
                    snippet,
                    rank,
                    published,
                })
            }
        })
        .collect()
}

fn preferred_release_rank(hit: &RawHit, versions: &[String]) -> u8 {
    let haystack = format!("{} {}", hit.title, hit.url).to_ascii_lowercase();
    for version in versions {
        let version = version.to_ascii_lowercase();
        if haystack.contains(&format!("{version}.0")) {
            return 0;
        }
        if haystack.contains(&version) {
            return 1;
        }
    }
    2
}

/// GitHub `/releases` is a bare JSON array. The published date is the answer
/// to "when did X ship", so it travels into `RawHit.published` and the tool
/// output shows it next to the release.
fn parse_github_releases(v: &Value) -> Vec<RawHit> {
    let Some(items) = v.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .take(100)
        .enumerate()
        .filter_map(|(rank, release)| {
            let tag = release["tag_name"].as_str()?.trim();
            let url = release["html_url"].as_str()?.trim();
            if tag.is_empty() || !url.starts_with("http") {
                return None;
            }
            let name = release["name"].as_str().unwrap_or("").trim();
            let title = if name.is_empty()
                || name
                    .to_ascii_lowercase()
                    .contains(&tag.to_ascii_lowercase())
            {
                if name.is_empty() {
                    tag.to_string()
                } else {
                    name.to_string()
                }
            } else {
                format!("{name} ({tag})")
            };
            let published = release["published_at"]
                .as_str()
                .map(|s| s.split('T').next().unwrap_or(s).to_string());
            let body = release["body"].as_str().unwrap_or("");
            let snippet: String = body
                .split_whitespace()
                .take(50)
                .collect::<Vec<_>>()
                .join(" ");
            Some(RawHit {
                title,
                url: url.to_string(),
                snippet,
                rank,
                published,
            })
        })
        .collect()
}

fn parse_mdn(v: &Value) -> Vec<RawHit> {
    let Some(docs) = v["documents"].as_array() else {
        return Vec::new();
    };
    docs.iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let title = it["title"].as_str()?.trim().to_string();
            let path = it["mdn_url"].as_str()?;
            let url = if path.starts_with("http") {
                path.to_string()
            } else {
                format!("https://developer.mozilla.org{path}")
            };
            let snippet = it["summary"].as_str().unwrap_or("").trim().to_string();
            Some(RawHit {
                title,
                url,
                snippet,
                rank,
                published: None,
            })
        })
        .collect()
}

fn parse_crates(v: &Value) -> Vec<RawHit> {
    let Some(crates) = v["crates"].as_array() else {
        return Vec::new();
    };
    crates
        .iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let name = it["name"].as_str()?;
            let version = it["max_version"].as_str().unwrap_or("");
            let desc = it["description"]
                .as_str()
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let downloads = it["downloads"].as_i64().unwrap_or(0);
            let published = it["updated_at"].as_str().and_then(html::parse_date_iso);
            Some(RawHit {
                title: format!("{name} {version}").trim().to_string(),
                url: format!("https://crates.io/crates/{name}"),
                snippet: format!("{desc} (crates.io, {downloads} downloads)")
                    .trim()
                    .to_string(),
                rank,
                published,
            })
        })
        .collect()
}

fn parse_npm(v: &Value) -> Vec<RawHit> {
    let Some(objects) = v["objects"].as_array() else {
        return Vec::new();
    };
    objects
        .iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let pkg = &it["package"];
            let name = pkg["name"].as_str()?;
            let version = pkg["version"].as_str().unwrap_or("");
            let desc = pkg["description"].as_str().unwrap_or("").trim();
            let published = pkg["date"].as_str().and_then(html::parse_date_iso);
            Some(RawHit {
                title: format!("{name} {version}").trim().to_string(),
                url: format!("https://www.npmjs.com/package/{name}"),
                snippet: desc.to_string(),
                rank,
                published,
            })
        })
        .collect()
}

fn parse_arxiv(body: &str) -> Vec<RawHit> {
    html::parse_rss_or_atom(body)
        .into_iter()
        .take(5)
        .enumerate()
        .map(|(rank, item)| RawHit {
            title: item.title,
            url: item.url,
            snippet: item.snippet,
            rank,
            published: item.published,
        })
        .collect()
}

fn parse_openalex(v: &Value) -> Vec<RawHit> {
    let Some(results) = v["results"].as_array() else {
        return Vec::new();
    };
    results
        .iter()
        .take(5)
        .enumerate()
        .filter_map(|(rank, it)| {
            let title = it["title"].as_str()?.trim().to_string();
            if title.is_empty() {
                return None;
            }
            let landing = it["primary_location"]["landing_page_url"]
                .as_str()
                .filter(|u| u.starts_with("http"));
            let url = landing
                .or_else(|| it["doi"].as_str().filter(|u| u.starts_with("http")))
                .or_else(|| it["id"].as_str())?
                .to_string();
            let year = it["publication_year"].as_i64().unwrap_or(0);
            let cited = it["cited_by_count"].as_i64().unwrap_or(0);
            let published = (year > 0).then(|| format!("{year:04}"));
            Some(RawHit {
                title,
                url,
                snippet: format!("OpenAlex scholarly work ({year}, {cited} citations)"),
                rank,
                published,
            })
        })
        .collect()
}

/// Optional non-blocking BYOK augmentation if user already configured a paid search API key.
pub async fn run_optional_byok(client: &reqwest::Client, plan: &QueryPlan) -> Vec<SourceResult> {
    let mut out = Vec::new();
    if let Ok(key) = std::env::var("TAVILY_API_KEY") {
        let key = key.trim().to_string();
        if !key.is_empty() {
            if let Some(res) = run_tavily(client, &key, plan).await {
                out.push(res);
            }
        }
    }
    if let Ok(key) = std::env::var("BRAVE_API_KEY") {
        let key = key.trim().to_string();
        if !key.is_empty() {
            if let Some(res) = run_brave_api(client, &key, plan).await {
                out.push(res);
            }
        }
    }
    out
}

async fn run_tavily(
    client: &reqwest::Client,
    api_key: &str,
    plan: &QueryPlan,
) -> Option<SourceResult> {
    let body = serde_json::json!({
        "api_key": api_key,
        "query": plan.raw,
        "max_results": 8,
        "search_depth": "basic"
    });
    let resp = client
        .post("https://api.tavily.com/search")
        .timeout(Duration::from_millis(2600))
        .json(&body)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: Value = resp.json().await.ok()?;
    let items = json["results"].as_array()?;
    let hits: Vec<RawHit> = items
        .iter()
        .enumerate()
        .filter_map(|(rank, it)| {
            let url = it["url"].as_str()?.to_string();
            let title = it["title"].as_str()?.trim().to_string();
            let snippet = it["content"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() || !url.starts_with("http") {
                return None;
            }
            Some(RawHit {
                title,
                url,
                snippet,
                rank,
                published: it["published_date"].as_str().and_then(html::parse_date_iso),
            })
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    Some(SourceResult {
        source: "tavily_byok".to_string(),
        is_vertical: false,
        weight: 1.15,
        outcome: SourceOutcome::Ok,
        hits,
    })
}

async fn run_brave_api(
    client: &reqwest::Client,
    api_key: &str,
    plan: &QueryPlan,
) -> Option<SourceResult> {
    let q: String = url::form_urlencoded::byte_serialize(plan.raw.as_bytes()).collect();
    let url = format!("https://api.search.brave.com/res/v1/web/search?q={q}&count=8");
    let resp = client
        .get(&url)
        .timeout(Duration::from_millis(2600))
        .header("X-Subscription-Token", api_key)
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: Value = resp.json().await.ok()?;
    let items = json["web"]["results"].as_array()?;
    let hits: Vec<RawHit> = items
        .iter()
        .enumerate()
        .filter_map(|(rank, it)| {
            let url = it["url"].as_str()?.to_string();
            let title = it["title"].as_str()?.trim().to_string();
            let snippet = html::strip_html_tags(it["description"].as_str().unwrap_or(""));
            if title.is_empty() || !url.starts_with("http") {
                return None;
            }
            Some(RawHit {
                title,
                url,
                snippet,
                rank,
                published: None,
            })
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    Some(SourceResult {
        source: "brave_byok".to_string(),
        is_vertical: false,
        weight: 1.15,
        outcome: SourceOutcome::Ok,
        hits,
    })
}
