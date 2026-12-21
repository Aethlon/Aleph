//! Bounded top-result page enrichment & SSRF-safe readable passage extraction.
//!
//! Fetches the highest-ranked web results concurrently within a strict batch
//! deadline (~950ms) so search latency stays low while agents receive real,
//! query-relevant page passages instead of truncated SERP teasers.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use url::Url;

use super::engines::serp_challenge;
use super::html::HtmlDoc;
use super::query::{self, QueryPlan};
use super::rank::{self, RankedHit};

const ENRICH_BATCH_DEADLINE: Duration = Duration::from_millis(950);
const ENRICH_REQ_TIMEOUT: Duration = Duration::from_millis(850);
const ENRICH_TOP_K: usize = 4;
const MAX_PAGE_BYTES: usize = 384 * 1024;
const PASSAGE_BUDGET_CHARS: usize = 420;

/// Checks whether an IP address is private, loopback, link-local, metadata, or non-routable.
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_v4(v4),
        IpAddr::V6(v6) => is_forbidden_v6(v6),
    }
}

fn is_forbidden_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        // 100.64.0.0/10 (Carrier-Grade NAT / Tailscale / internal overlays)
        || (o[0] == 100 && (o[1] & 0b1100_0000) == 64)
        // 0.0.0.0/8 ("this network")
        || o[0] == 0
}

fn is_forbidden_v6(v6: Ipv6Addr) -> bool {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_v4(mapped);
    }
    let seg = v6.segments();
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        // ULA fc00::/7
        || (seg[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (seg[0] & 0xffc0) == 0xfe80
}

/// Validates scheme, hostname, and resolved DNS addresses to block SSRF into loopback/LAN/metadata.
pub async fn validate_public_url(raw_url: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw_url).map_err(|e| format!("invalid url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("unsupported scheme".to_string());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "missing host".to_string())?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err("forbidden host".to_string());
    }
    if let Ok(ip) = host
        .trim_matches(|c| c == '[' || c == ']')
        .parse::<IpAddr>()
    {
        if is_forbidden_ip(ip) {
            return Err("forbidden IP literal".to_string());
        }
        return Ok(parsed);
    }

    let port = parsed
        .port_or_known_default()
        .unwrap_or(if parsed.scheme() == "https" { 443 } else { 80 });
    let lookup = tokio::time::timeout(
        Duration::from_millis(300),
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await
    .map_err(|_| "dns lookup timeout".to_string())?
    .map_err(|e| format!("dns lookup failed: {e}"))?;

    let mut any = false;
    for addr in lookup {
        any = true;
        if is_forbidden_ip(addr.ip()) {
            return Err("resolved to private/loopback IP".to_string());
        }
    }
    if !any {
        return Err("no dns addresses".to_string());
    }
    Ok(parsed)
}

#[derive(Debug)]
pub(super) enum PageFetchOutcome {
    Enriched {
        excerpt: String,
        published: Option<String>,
        better_title: Option<String>,
    },
    /// Dead URL or soft-404: safe to demote in ranking.
    DeadLink,
    /// Bot/CAPTCHA/auth wall or timeout: leave ranking strictly untouched (no bypass).
    Neutral,
}

/// Concurrently enriches the top few results inside `ENRICH_BATCH_DEADLINE`.
pub async fn enrich_top_results(
    client: &reqwest::Client,
    plan: &QueryPlan,
    hits: &mut [RankedHit],
) {
    let candidate_indices: Vec<usize> = hits
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            !h.from_page || h.snippet.chars().count() < 120 || rank::looks_like_teaser(&h.snippet)
        })
        .take(ENRICH_TOP_K)
        .map(|(i, _)| i)
        .collect();

    if candidate_indices.is_empty() {
        return;
    }

    let mut futures = FuturesUnordered::new();
    for idx in candidate_indices {
        let url = hits[idx].url.clone();
        futures.push(async move {
            let outcome = fetch_and_extract_page(client, plan, &url).await;
            (idx, outcome)
        });
    }

    let deadline = tokio::time::sleep(ENRICH_BATCH_DEADLINE);
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            _ = &mut deadline => break,
            maybe = futures.next() => {
                let Some((idx, outcome)) = maybe else {
                    break;
                };
                if let Some(hit) = hits.get_mut(idx) {
                    match outcome {
                        PageFetchOutcome::Enriched { excerpt, published, better_title } => {
                            if !excerpt.is_empty() {
                                hit.excerpt = Some(excerpt);
                                hit.from_page = true;
                            }
                            if hit.published.is_none() {
                                hit.published = published;
                            }
                            if let Some(t) = better_title {
                                if hit.title.ends_with("...") && t.chars().count() > 8 {
                                    hit.title = t;
                                }
                            }
                        }
                        PageFetchOutcome::DeadLink => {
                            hit.score *= 0.5;
                        }
                        PageFetchOutcome::Neutral => {}
                    }
                }
            }
        }
    }
}

async fn fetch_and_extract_page(
    client: &reqwest::Client,
    plan: &QueryPlan,
    raw_url: &str,
) -> PageFetchOutcome {
    let mut current_url = raw_url.to_string();
    let mut resp = None;

    // Follow at most 2 redirects manually with full SSRF check on every hop.
    for _hop in 0..=2 {
        let Ok(safe_url) = validate_public_url(&current_url).await else {
            return PageFetchOutcome::Neutral;
        };
        let res = client
            .get(safe_url.as_str())
            .timeout(ENRICH_REQ_TIMEOUT)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.5",
            )
            .send()
            .await;

        let Ok(r) = res else {
            return PageFetchOutcome::Neutral;
        };
        if r.status().is_redirection() {
            let Some(loc) = r.headers().get("location").and_then(|v| v.to_str().ok()) else {
                return PageFetchOutcome::Neutral;
            };
            let Ok(next) = safe_url.join(loc) else {
                return PageFetchOutcome::Neutral;
            };
            current_url = next.to_string();
            continue;
        }
        resp = Some(r);
        break;
    }

    let Some(r) = resp else {
        return PageFetchOutcome::Neutral;
    };

    let status = r.status().as_u16();
    if status == 404 || status == 410 {
        return PageFetchOutcome::DeadLink;
    }
    if status == 401 || status == 403 || status == 429 || status >= 500 {
        return PageFetchOutcome::Neutral;
    }

    let ct = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !(ct.is_empty() || ct.contains("html") || ct.starts_with("text/")) {
        return PageFetchOutcome::Neutral;
    }

    let Ok(bytes) = read_bounded_bytes(r, MAX_PAGE_BYTES).await else {
        return PageFetchOutcome::Neutral;
    };
    let html_str = super::html::decode_body_bytes(&bytes);

    if serp_challenge(&html_str) {
        return PageFetchOutcome::Neutral;
    }

    extract_page_evidence(plan, &html_str, ct.starts_with("text/plain"))
}

async fn read_bounded_bytes(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, ()> {
    let mut out = Vec::with_capacity(32 * 1024);
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = max_bytes.saturating_sub(out.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= max_bytes {
            break;
        }
    }
    Ok(out)
}

/// Extracts metadata, detects soft-404s, and chooses the most query-relevant passage from HTML/text.
pub fn extract_page_evidence(
    plan: &QueryPlan,
    body: &str,
    is_plain_text: bool,
) -> PageFetchOutcome {
    if is_plain_text {
        let clean = rank::sanitize_untrusted(body, 2000);
        if let Some(p) = select_best_passage(&plan.topic_terms, &[clean]) {
            return PageFetchOutcome::Enriched {
                excerpt: p,
                published: None,
                better_title: None,
            };
        }
        return PageFetchOutcome::Neutral;
    }

    let doc = HtmlDoc::parse(body);

    let title_text = doc
        .select_first(0, |_, el| el.tag == "title")
        .map(|id| rank::sanitize_untrusted(&doc.text(id), 220))
        .unwrap_or_default();

    let title_lower = title_text.to_ascii_lowercase();
    if title_lower.contains("404 not found")
        || title_lower.contains("page not found")
        || title_lower.starts_with("404 ")
        || title_lower == "not found"
    {
        return PageFetchOutcome::DeadLink;
    }

    let meta_desc = extract_meta_content(&doc, "description")
        .or_else(|| extract_meta_content(&doc, "og:description"))
        .map(|s| rank::sanitize_untrusted(&s, PASSAGE_BUDGET_CHARS));

    let published = extract_meta_content(&doc, "article:published_time")
        .or_else(|| extract_meta_content(&doc, "pubdate"))
        .or_else(|| {
            doc.select_first(0, |id, el| {
                el.tag == "time" && doc.attr(id, "datetime").is_some()
            })
            .and_then(|id| doc.attr(id, "datetime").map(str::to_string))
        })
        .and_then(|d| super::html::parse_date_iso(&d));

    // Collect readable prose/code paragraphs while excluding nav/header/footer/aside/hidden subtrees.
    let scope = doc
        .select_first(0, |_, el| el.tag == "main" || el.tag == "article")
        .unwrap_or(0);

    let mut blocks = Vec::new();
    for nid in doc.descendants(scope) {
        let Some(el) = doc.element(nid) else {
            continue;
        };
        if !matches!(el.tag.as_str(), "p" | "li" | "dd" | "blockquote" | "pre") {
            continue;
        }
        let in_chrome = std::iter::once(nid).chain(doc.ancestors(nid)).any(|aid| {
            doc.element(aid)
                .is_some_and(|ae| matches!(ae.tag.as_str(), "nav" | "footer" | "header" | "aside"))
                || doc.attr(aid, "hidden").is_some()
                || doc
                    .attr(aid, "aria-hidden")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        });
        if in_chrome {
            continue;
        }
        let txt = rank::sanitize_untrusted(&doc.text(nid), 1200);
        if txt.chars().count() >= 40 && !is_cookie_or_banner(&txt) {
            blocks.push(txt);
            if blocks.len() >= 45 {
                break;
            }
        }
    }

    if let Some(desc) = meta_desc.filter(|d| d.chars().count() >= 45) {
        blocks.push(desc);
    }

    let excerpt = select_best_passage(&plan.topic_terms, &blocks).unwrap_or_default();
    if excerpt.is_empty() {
        return PageFetchOutcome::Neutral;
    }

    PageFetchOutcome::Enriched {
        excerpt,
        published,
        better_title: (!title_text.is_empty()).then_some(title_text),
    }
}

fn extract_meta_content(doc: &HtmlDoc, name_or_prop: &str) -> Option<String> {
    let id = doc.select_first(0, |id, el| {
        el.tag == "meta"
            && (doc
                .attr(id, "name")
                .is_some_and(|n| n.eq_ignore_ascii_case(name_or_prop))
                || doc
                    .attr(id, "property")
                    .is_some_and(|p| p.eq_ignore_ascii_case(name_or_prop)))
            && doc.attr(id, "content").is_some()
    })?;
    doc.attr(id, "content")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn is_cookie_or_banner(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("accept all cookies")
        || lower.contains("we use cookies")
        || lower.contains("privacy policy") && text.chars().count() < 120
        || lower.contains("sign up for our newsletter")
}

fn select_best_passage(topic_terms: &[String], blocks: &[String]) -> Option<String> {
    let mut best_score = -1.0_f64;
    let mut best_passage = None;

    for (idx, block) in blocks.iter().enumerate() {
        let cut = rank::cut_at_sentence_or_word(block, PASSAGE_BUDGET_CHARS);
        let cover = if topic_terms.is_empty() {
            0.0
        } else {
            topic_terms
                .iter()
                .filter(|t| query::matches_term(t, &cut))
                .count() as f64
                / (topic_terms.len() as f64)
        };
        let fill = (cut.chars().count().min(PASSAGE_BUDGET_CHARS) as f64
            / PASSAGE_BUDGET_CHARS as f64)
            * 0.10;
        let teaser_penalty = if rank::looks_like_teaser(&cut) {
            -0.20
        } else {
            0.0
        };
        let early_bias = ((45_usize.saturating_sub(idx)) as f64) * 0.001;
        let score = cover + fill + teaser_penalty + early_bias;
        if score > best_score {
            best_score = score;
            best_passage = Some(cut);
        }
    }

    best_passage
}
