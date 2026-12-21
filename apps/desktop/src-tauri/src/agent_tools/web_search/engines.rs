//! Keyless multi-engine SERP clients, redirect decoders, challenge guards,
//! HTML/RSS parsers, and structure-based fallback extraction.

use std::collections::HashSet;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use url::Url;

use super::html::{self, HtmlDoc};
use super::query::QueryPlan;

#[derive(Debug, Clone)]
pub struct RawHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub rank: usize,
    pub published: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceOutcome {
    Ok,
    Challenged,
    Junk,
    Empty,
    Failed,
}

#[derive(Debug, Clone)]
pub struct SourceResult {
    pub source: String,
    pub is_vertical: bool,
    pub weight: f64,
    pub outcome: SourceOutcome,
    pub hits: Vec<RawHit>,
}

#[derive(Debug, Clone, Copy)]
pub struct SerpEngineSpec {
    pub id: &'static str,
    pub is_rss: bool,
    pub weight: f64,
}

pub const SERP_ENGINES: &[SerpEngineSpec] = &[
    SerpEngineSpec {
        id: "bing_rss",
        is_rss: true,
        weight: 0.95,
    },
    SerpEngineSpec {
        id: "ddg_lite",
        is_rss: false,
        weight: 1.0,
    },
    SerpEngineSpec {
        id: "brave",
        is_rss: false,
        weight: 1.05,
    },
    SerpEngineSpec {
        id: "bing",
        is_rss: false,
        weight: 1.0,
    },
    SerpEngineSpec {
        id: "mojeek",
        is_rss: false,
        weight: 0.9,
    },
    SerpEngineSpec {
        id: "yahoo",
        is_rss: false,
        weight: 0.9,
    },
    SerpEngineSpec {
        id: "ddg_html",
        is_rss: false,
        weight: 0.95,
    },
];

pub fn build_serp_url(engine_id: &str, raw_query: &str) -> Option<String> {
    let encoded: String = url::form_urlencoded::byte_serialize(raw_query.as_bytes()).collect();
    match engine_id {
        "bing_rss" => Some(format!(
            "https://www.bing.com/search?q={encoded}&format=rss&count=15&setlang=en"
        )),
        "ddg_lite" => Some(format!("https://lite.duckduckgo.com/lite/?q={encoded}")),
        "ddg_html" => Some(format!("https://html.duckduckgo.com/html/?q={encoded}")),
        "bing" => Some(format!(
            "https://www.bing.com/search?q={encoded}&setlang=en"
        )),
        "brave" => Some(format!(
            "https://search.brave.com/search?q={encoded}&source=web"
        )),
        "mojeek" => Some(format!("https://www.mojeek.com/search?q={encoded}")),
        "yahoo" => Some(format!(
            "https://search.yahoo.com/search?p={encoded}&vl=lang_en"
        )),
        _ => None,
    }
}

/// Fetches and parses a single keyless SERP engine without bypassing challenges.
pub async fn run_serp_engine(
    client: &reqwest::Client,
    spec: SerpEngineSpec,
    plan: &QueryPlan,
) -> SourceResult {
    let source = spec.id;
    run_serp_query(client, spec, plan, &plan.engine_query, source).await
}

async fn run_serp_query(
    client: &reqwest::Client,
    spec: SerpEngineSpec,
    plan: &QueryPlan,
    query: &str,
    source: &str,
) -> SourceResult {
    let Some(url) = build_serp_url(spec.id, query) else {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    };

    let req = client
        .get(&url)
        .timeout(Duration::from_millis(3400))
        .header(
            "Accept",
            if spec.is_rss {
                "application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.8"
            } else {
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"
            },
        )
        .header("Accept-Language", "en-US,en;q=0.9");

    let resp = match req.send().await {
        Ok(r) => r,
        Err(_) => {
            return SourceResult {
                source: source.to_string(),
                is_vertical: false,
                weight: spec.weight,
                outcome: SourceOutcome::Failed,
                hits: Vec::new(),
            };
        }
    };

    let status = resp.status();
    if status.as_u16() == 403 || status.as_u16() == 429 || status.as_u16() == 503 {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Challenged,
            hits: Vec::new(),
        };
    }
    if !status.is_success() {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    }

    let final_url = resp.url().to_string();
    let Ok(raw_bytes) = resp.bytes().await else {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Failed,
            hits: Vec::new(),
        };
    };
    let body = html::decode_body_bytes(&raw_bytes);

    // Never attempt to bypass a CAPTCHA/anti-bot interstitial.
    if serp_challenge(&body) {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Challenged,
            hits: Vec::new(),
        };
    }

    let mut hits = if spec.is_rss {
        html::parse_rss_or_atom(&body)
            .into_iter()
            .enumerate()
            .map(|(rank, item)| RawHit {
                title: item.title,
                url: resolve_result_url(&item.url, None),
                snippet: item.snippet,
                rank,
                published: item.published,
            })
            .filter(|h| h.url.starts_with("http") && !is_serp_url(&h.url))
            .collect()
    } else {
        parse_serp_html(spec.id, &body, &final_url)
    };

    hits.retain(|h| plan.permits_candidate(&h.title, &h.url));

    if hits.is_empty() {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Empty,
            hits: Vec::new(),
        };
    }

    if !passes_answer_quality(plan, &hits) {
        return SourceResult {
            source: source.to_string(),
            is_vertical: false,
            weight: spec.weight,
            outcome: SourceOutcome::Junk,
            hits: Vec::new(),
        };
    }

    SourceResult {
        source: source.to_string(),
        is_vertical: false,
        weight: spec.weight,
        outcome: SourceOutcome::Ok,
        hits,
    }
}

/// Detects CAPTCHA or bot-check interstitials so we skip cleanly rather than polluting results.
pub fn serp_challenge(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "anomaly.js",
        "anomaly-modal",
        "bots use duckduckgo too",
        "please complete the following challenge",
        "confirm this search was made by a human",
        "/sorry/index",
        "unusual traffic from your computer",
        "cf-turnstile",
        "g-recaptcha",
        "hcaptcha.com/1/api.js",
        "verify you are human",
    ];
    MARKERS.iter().any(|m| lower.contains(m))
}

/// Filters off-topic HTTP-200 trending/spam lists that share zero substantive terms with the query.
pub fn passes_answer_quality(plan: &QueryPlan, hits: &[RawHit]) -> bool {
    if plan.topic_terms.is_empty() || hits.is_empty() {
        return !hits.is_empty();
    }
    const SOURCE_HINTS: &[&str] = &["arxiv", "wikipedia", "wiki", "mdn", "stackoverflow"];
    let substantive: Vec<&String> = plan
        .topic_terms
        .iter()
        .filter(|t| !SOURCE_HINTS.contains(&t.as_str()))
        .collect();
    let active: Vec<&String> = if substantive.is_empty() {
        plan.topic_terms.iter().collect()
    } else {
        substantive
    };

    let check_n = hits.len().min(6);
    let engaged = hits
        .iter()
        .take(check_n)
        .filter(|h| {
            let combined = format!("{} {} {}", h.title, h.snippet, h.url);
            active
                .iter()
                .any(|t| super::query::matches_term(t, &combined))
        })
        .count();
    engaged >= 1
}

pub fn parse_serp_html(engine_id: &str, body: &str, page_url: &str) -> Vec<RawHit> {
    let doc = HtmlDoc::parse(body);
    let mut hits = match engine_id {
        "ddg" | "ddg_lite" => parse_ddg_lite(&doc),
        "ddg_html" => parse_ddg_html(&doc),
        "bing" => parse_bing(&doc),
        "brave" => parse_brave(&doc),
        "mojeek" => parse_mojeek(&doc),
        "yahoo" => parse_yahoo(&doc),
        _ => Vec::new(),
    };

    hits.retain(|h| {
        h.url.starts_with("http") && !is_serp_url(&h.url) && !h.title.trim().is_empty()
    });

    if hits.len() < 3 && !page_url.is_empty() {
        let shaped = shape_extract(&doc, page_url);
        if shaped.len() > hits.len() {
            hits = shaped;
        }
    }

    hits
}

fn parse_ddg_lite(doc: &HtmlDoc) -> Vec<RawHit> {
    let links = doc.select_all(0, |id, el| {
        el.tag == "a" && doc.has_class(id, "result-link")
    });
    let snippets: Vec<String> = doc
        .select_all(0, |id, el| {
            el.tag == "td" && doc.has_class(id, "result-snippet")
        })
        .into_iter()
        .map(|id| doc.text(id))
        .collect();

    let mut out = Vec::new();
    for (rank, a_id) in links.into_iter().enumerate() {
        let raw_href = doc.attr(a_id, "href").unwrap_or("");
        let url = decode_ddg(raw_href);
        if !url.starts_with("http") {
            continue;
        }
        let title = doc.text(a_id);
        let snippet = snippets.get(rank).cloned().unwrap_or_default();
        out.push(RawHit {
            title,
            url,
            snippet,
            rank,
            published: None,
        });
    }
    out
}

fn parse_ddg_html(doc: &HtmlDoc) -> Vec<RawHit> {
    let links = doc.select_all(0, |id, el| el.tag == "a" && doc.has_class(id, "result__a"));
    let snippets: Vec<String> = doc
        .select_all(0, |id, _| doc.has_class(id, "result__snippet"))
        .into_iter()
        .map(|id| doc.text(id))
        .collect();

    let mut out = Vec::new();
    for (rank, a_id) in links.into_iter().enumerate() {
        let raw_href = doc.attr(a_id, "href").unwrap_or("");
        let url = decode_ddg(raw_href);
        if !url.starts_with("http") {
            continue;
        }
        let title = doc.text(a_id);
        let snippet = snippets.get(rank).cloned().unwrap_or_default();
        out.push(RawHit {
            title,
            url,
            snippet,
            rank,
            published: None,
        });
    }
    out
}

fn parse_bing(doc: &HtmlDoc) -> Vec<RawHit> {
    let items = doc.select_all(0, |id, el| el.tag == "li" && doc.has_class(id, "b_algo"));
    let mut out = Vec::new();
    for (rank, li) in items.into_iter().enumerate() {
        let h2_id = doc.select_first(li, |_, el| el.tag == "h2");
        let a_id = h2_id
            .and_then(|h2| {
                doc.select_first(h2, |id, el| el.tag == "a" && doc.attr(id, "href").is_some())
            })
            .or_else(|| {
                doc.select_first(li, |id, el| {
                    el.tag == "a"
                        && doc.attr(id, "href").is_some()
                        && (doc.has_class(id, "tilk") || doc.attr(id, "data-h").is_some())
                })
            })
            .or_else(|| {
                doc.select_first(li, |id, el| el.tag == "a" && doc.attr(id, "href").is_some())
            });

        let Some(a_id) = a_id else {
            continue;
        };
        let url = decode_bing(doc.attr(a_id, "href").unwrap_or(""));
        if !url.starts_with("http") {
            continue;
        }
        let mut title = doc.text(a_id);
        if title.is_empty() {
            title = h2_id.map(|h2| doc.text(h2)).unwrap_or_default();
        }
        if title.is_empty() {
            continue;
        }

        let snippet = doc
            .select_first(li, |id, el| {
                (doc.has_class(id, "b_caption") && el.tag != "span")
                    || doc.has_class(id, "b_lineclamp2")
                    || doc.has_class(id, "b_lineclamp3")
                    || doc.has_class(id, "b_lineclamp4")
                    || (el.tag == "p" && doc.attr(id, "data-text").is_some())
            })
            .map(|cap_id| {
                if doc.has_class(cap_id, "b_caption") {
                    doc.select_first(cap_id, |_, el| el.tag == "p")
                        .map(|p| doc.text(p))
                        .unwrap_or_else(|| doc.text(cap_id))
                } else {
                    doc.text(cap_id)
                }
            })
            .unwrap_or_default();

        out.push(RawHit {
            title,
            url,
            snippet,
            rank,
            published: None,
        });
    }
    out
}

fn parse_brave(doc: &HtmlDoc) -> Vec<RawHit> {
    let blocks = doc.select_all(0, |id, el| {
        el.tag == "div" && doc.attr(id, "data-type") == Some("web")
    });
    let mut out = Vec::new();
    for (rank, block) in blocks.into_iter().enumerate() {
        let Some(a_id) = doc.select_first(block, |id, el| {
            el.tag == "a" && doc.attr(id, "href").is_some()
        }) else {
            continue;
        };
        let url = doc.attr(a_id, "href").unwrap_or("").to_string();
        if !url.starts_with("http") {
            continue;
        }
        let title = doc
            .select_first(a_id, |id, _| doc.has_class(id, "title"))
            .or_else(|| doc.select_first(block, |id, _| doc.has_class(id, "title")))
            .map(|id| doc.text(id))
            .unwrap_or_else(|| doc.text(a_id));

        if title.is_empty() {
            continue;
        }
        let full = doc
            .select_first(block, |id, _| doc.has_class(id, "generic-snippet"))
            .map(|id| doc.text(id))
            .unwrap_or_default();
        let snippet = full
            .replace(&title, "")
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .to_string();

        out.push(RawHit {
            title,
            url,
            snippet,
            rank,
            published: None,
        });
    }
    out
}

fn parse_mojeek(doc: &HtmlDoc) -> Vec<RawHit> {
    let lists = doc.select_all(0, |id, el| {
        el.tag == "ul" && doc.has_class(id, "results-standard")
    });
    let mut out = Vec::new();
    for list in lists {
        let items = doc.select_all(list, |_, el| el.tag == "li");
        for li in items {
            let h2_id = doc.select_first(li, |_, el| el.tag == "h2");
            let a_id = h2_id.and_then(|h2| {
                doc.select_first(h2, |id, el| {
                    el.tag == "a" && doc.has_class(id, "title") && doc.attr(id, "href").is_some()
                })
                .or_else(|| {
                    doc.select_first(h2, |id, el| el.tag == "a" && doc.attr(id, "href").is_some())
                })
            });
            let Some(a_id) = a_id else {
                continue;
            };
            let url = doc.attr(a_id, "href").unwrap_or("").to_string();
            if !url.starts_with("http") {
                continue;
            }
            let title = doc.text(a_id);
            if title.is_empty() {
                continue;
            }
            let snippet = doc
                .select_first(li, |id, el| el.tag == "p" && doc.has_class(id, "s"))
                .map(|p| doc.text(p))
                .unwrap_or_default();
            out.push(RawHit {
                title,
                url,
                snippet,
                rank: out.len(),
                published: None,
            });
        }
    }
    out
}

fn parse_yahoo(doc: &HtmlDoc) -> Vec<RawHit> {
    let items = doc.select_all(0, |id, el| {
        el.tag == "div" && (doc.has_class(id, "algo") || doc.has_class(id, "compTitle"))
    });
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        let a_id = doc
            .select_first(item, |id, el| {
                el.tag == "a"
                    && doc
                        .attr(id, "href")
                        .is_some_and(|h| h.contains("RU=") || h.contains("_url="))
                    && (doc.has_class(id, "title")
                        || doc.attr(id, "data-matarget").is_some()
                        || doc.attr(id, "data-mat").is_some())
            })
            .or_else(|| {
                doc.select_first(item, |id, el| {
                    el.tag == "a"
                        && doc
                            .attr(id, "href")
                            .is_some_and(|h| h.contains("RU=") || h.contains("_url="))
                })
            })
            .or_else(|| {
                doc.select_first(item, |id, el| {
                    el.tag == "a" && doc.attr(id, "href").is_some()
                })
            });

        let Some(a_id) = a_id else {
            continue;
        };
        let url = decode_yahoo(doc.attr(a_id, "href").unwrap_or(""));
        if !url.starts_with("http") || is_serp_url(&url) {
            continue;
        }
        let key = super::rank::canonical_url_key(&url);
        if !seen.insert(key) {
            continue;
        }
        let mut title = doc
            .select_first(item, |_, el| el.tag == "h3")
            .map(|h3| doc.text(h3))
            .unwrap_or_else(|| doc.text(a_id));
        if title.is_empty() {
            title = doc.text(a_id);
        }
        if title.is_empty() {
            continue;
        }
        let snippet = doc
            .select_first(item, |id, el| {
                doc.has_class(id, "compText") || el.tag == "p"
            })
            .map(|p| doc.text(p))
            .unwrap_or_default();
        out.push(RawHit {
            title,
            url,
            snippet,
            rank: out.len(),
            published: None,
        });
    }
    out
}

/// Structure-based fallback extraction (`donsetch`-style `shape_extract`):
/// recovers results if an engine restyled CSS classes.
pub fn shape_extract(doc: &HtmlDoc, page_url: &str) -> Vec<RawHit> {
    let Ok(base) = Url::parse(page_url) else {
        return Vec::new();
    };
    let page_host = base
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_ascii_lowercase();

    let anchors = doc.select_all(0, |id, el| el.tag == "a" && doc.attr(id, "href").is_some());
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for anchor_id in anchors {
        if out.len() >= 15 {
            break;
        }
        let in_chrome = std::iter::once(anchor_id)
            .chain(doc.ancestors(anchor_id))
            .any(|nid| {
                let Some(el) = doc.element(nid) else {
                    return false;
                };
                matches!(el.tag.as_str(), "nav" | "footer" | "header")
                    || doc.attr(nid, "hidden").is_some()
                    || doc.attr(nid, "inert").is_some()
                    || doc
                        .attr(nid, "aria-hidden")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
                    || doc.attr(nid, "role").is_some_and(|r| {
                        r.split_ascii_whitespace()
                            .any(|w| matches!(w, "navigation" | "banner" | "contentinfo"))
                    })
            });
        if in_chrome {
            continue;
        }

        let raw_href = doc.attr(anchor_id, "href").unwrap_or("");
        let resolved = resolve_result_url(raw_href, Some(&base));
        let Ok(parsed) = Url::parse(&resolved) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") || is_serp_url(&resolved) {
            continue;
        }
        let host = parsed
            .host_str()
            .unwrap_or("")
            .trim_start_matches("www.")
            .to_ascii_lowercase();
        if host.is_empty() || host == page_host {
            continue;
        }

        // Climb to the enclosing result card container (60..1600 chars, <= 3 outbound anchors).
        let mut block = None;
        for anc in doc.ancestors(anchor_id) {
            let txt = doc.text(anc);
            let len = txt.chars().count();
            if len > 1600 {
                break;
            }
            if len >= 60 {
                let anchor_count = doc
                    .select_all(anc, |id, el| {
                        el.tag == "a" && doc.attr(id, "href").is_some()
                    })
                    .len();
                if anchor_count <= 4 {
                    block = Some((anc, txt));
                    break;
                }
            }
        }
        let Some((block_id, full_txt)) = block else {
            continue;
        };

        let title = doc
            .select_first(block_id, |_, el| {
                matches!(el.tag.as_str(), "h1" | "h2" | "h3" | "h4")
            })
            .map(|h| doc.text(h))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| doc.text(anchor_id));

        if title.trim().chars().count() < 4 {
            continue;
        }
        let key = super::rank::canonical_url_key(&resolved);
        if !seen.insert(key) {
            continue;
        }
        let snippet: String = full_txt
            .replace(&title, "")
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .chars()
            .take(360)
            .collect();

        out.push(RawHit {
            title,
            url: resolved,
            snippet,
            rank: out.len(),
            published: None,
        });
    }

    out
}

pub fn resolve_result_url(href: &str, base: Option<&Url>) -> String {
    let trimmed = href.trim();
    let absolute = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if let Some(b) = base {
        b.join(trimmed)
            .map(|u| u.to_string())
            .unwrap_or_else(|_| trimmed.to_string())
    } else if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };

    if absolute.contains("duckduckgo.com") || absolute.contains("uddg=") {
        return decode_ddg(&absolute);
    }
    if absolute.contains("bing.com/ck/a") {
        return decode_bing(&absolute);
    }
    if absolute.contains("search.yahoo.com") {
        return decode_yahoo(&absolute);
    }
    absolute
}

/// Decodes DDG `/l/?uddg=...` redirects.
pub fn decode_ddg(href: &str) -> String {
    if let Some((_, q)) = href.split_once("uddg=") {
        let raw = q.split('&').next().unwrap_or(q);
        if let Ok(decoded) = urlencoding::decode(raw) {
            if decoded.starts_with("http://") || decoded.starts_with("https://") {
                return decoded.into_owned();
            }
        }
    }
    if href.starts_with("//") {
        return format!("https:{href}");
    }
    href.to_string()
}

/// Decodes Bing `/ck/a?...&u=a1<base64url>` click wrappers.
pub fn decode_bing(href: &str) -> String {
    if href.contains("bing.com/ck/a") {
        if let Some((_, u)) = href.split_once("&u=").or_else(|| href.split_once("?u=")) {
            let u = u.split('&').next().unwrap_or(u);
            if let Some(b64) = u.strip_prefix("a1") {
                if let Ok(bytes) = URL_SAFE_NO_PAD.decode(b64.trim_end_matches('=')) {
                    if let Ok(decoded) = String::from_utf8(bytes) {
                        if decoded.starts_with("http://") || decoded.starts_with("https://") {
                            return decoded;
                        }
                    }
                }
            }
        }
    }
    href.to_string()
}

/// Decodes Yahoo `RU=` / `_url=` redirect links, dropping `/aclick` ads and `/RK=`/`/RS=`/`/RV=` tails.
pub fn decode_yahoo(href: &str) -> String {
    let host = href
        .split_once("://")
        .map_or(href, |(_, rest)| rest)
        .split(['/', '?'])
        .next()
        .unwrap_or("");
    if !host.ends_with(".search.yahoo.com") && !href.contains("search.yahoo.com/search") {
        return href.to_string();
    }
    for param in ["RU=", "_url="] {
        if let Some((_, after)) = href.split_once(param) {
            let raw = after.split(['&', ';']).next().unwrap_or(after);
            if let Ok(decoded) = urlencoding::decode(raw) {
                let decoded = decoded.into_owned();
                if decoded.starts_with("http://") || decoded.starts_with("https://") {
                    if is_ad_click(&decoded) {
                        return String::new();
                    }
                    return strip_yahoo_tracking(&decoded);
                }
            }
        }
    }
    String::new()
}

fn is_ad_click(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.host_str()
            .is_some_and(|h| h == "bing.com" || h.ends_with(".bing.com"))
            && u.path().starts_with("/aclick")
    })
}

fn strip_yahoo_tracking(url: &str) -> String {
    for marker in ["/RK=", "/RS=", "/RV="] {
        if let Some(idx) = url.find(marker) {
            return url[..idx].to_string();
        }
    }
    url.to_string()
}

/// Rejects search engine internal/pagination/redirect/ad URLs from result sets.
pub fn is_serp_url(raw_url: &str) -> bool {
    let Ok(u) = Url::parse(raw_url) else {
        return true;
    };
    let Some(host) = u.host_str() else {
        return true;
    };
    let h = host.trim_start_matches("www.").to_ascii_lowercase();
    let path = u.path();
    match h.as_str() {
        "duckduckgo.com" | "lite.duckduckgo.com" | "html.duckduckgo.com" => true,
        "bing.com" => {
            path.starts_with("/search")
                || path.starts_with("/ck/")
                || path.starts_with("/aclick")
                || path.starts_with("/images")
                || path.starts_with("/videos")
        }
        "search.brave.com" | "mojeek.com" => path.starts_with("/search") || path == "/",
        "google.com" => path.starts_with("/search") || path.starts_with("/sorry"),
        "yandex.com" | "yandex.ru" => path.starts_with("/search"),
        _ if h.ends_with(".search.yahoo.com") || h == "search.yahoo.com" => true,
        _ => false,
    }
}
