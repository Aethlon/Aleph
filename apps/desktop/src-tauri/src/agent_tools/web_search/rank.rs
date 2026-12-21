//! Result normalization, independent family clustering, Weighted RRF +
//! Consensus ranking, BM25+ lexical tie-breaking, entity/version coverage
//! penalties, evidence snippet picking, syndication collapse, and host diversity.

use std::collections::{HashMap, HashSet};

use once_cell::sync::Lazy;
use regex::Regex;
use url::Url;

use super::engines::SourceResult;
use super::query::{self, QueryIntent, QueryPlan};

const RRF_K: f64 = 60.0;
const CONSENSUS_MULT: f64 = 0.5;
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const BM25_DELTA: f64 = 1.0;
const TIE_WINDOW: f64 = 0.05;
const MAX_RESULTS_POOL: usize = 24;
const PER_HOST_DEFAULT: usize = 2;

const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "fbclid",
    "gclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "ref",
    "ref_src",
    "si",
    "s",
];

#[derive(Debug, Clone)]
pub struct RankedHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub excerpt: Option<String>,
    pub published: Option<String>,
    pub sources: Vec<String>,
    pub score: f64,
    pub from_page: bool,
}

/// Normalizes a URL into its canonical dedup/consensus key (`donsetch` `norm_key` style):
/// lowercases host, strips `www.`, removes fragment, removes tracking params, folds arXiv pdf/version URLs.
pub fn canonical_url_key(raw: &str) -> String {
    let Ok(mut u) = Url::parse(raw.trim()) else {
        return raw.trim().to_ascii_lowercase();
    };
    u.set_fragment(None);

    let host = u
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    if !host.is_empty() {
        let _ = u.set_host(Some(&host));
    }

    // Fold arXiv `/pdf/XXXX.XXXXvN(.pdf)` and `/abs/XXXX.XXXXvN` to canonical `/abs/XXXX.XXXX`.
    if host == "arxiv.org" {
        let path = u.path().to_string();
        if let Some(rest) = path
            .strip_prefix("/pdf/")
            .or_else(|| path.strip_prefix("/abs/"))
        {
            let trimmed = rest.trim_end_matches(".pdf");
            let unversioned = strip_arxiv_version(trimmed);
            u.set_path(&format!("/abs/{unversioned}"));
        }
    }

    // Strip tracking query parameters while keeping semantic parameters sorted.
    let mut kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            let kl = k.to_ascii_lowercase();
            !kl.starts_with("utm_") && !TRACKING_PARAMS.contains(&kl.as_str())
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        u.set_query(None);
    } else {
        kept.sort();
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in kept {
            ser.append_pair(&k, &v);
        }
        let q = ser.finish();
        u.set_query(Some(&q));
    }

    let mut out = u.to_string();
    if out.ends_with('/') && u.query().is_none() && u.path() != "/" {
        out.pop();
    }
    out
}

fn strip_arxiv_version(id: &str) -> &str {
    if let Some((base, suffix)) = id.rsplit_once('v') {
        if !base.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            return base;
        }
    }
    id
}

/// Clusters syndicated engine pairs (Jaccard URL overlap >= 0.55) into independent families
/// so two mirrors (e.g. ddg_lite + ddg_html) count as one family for consensus boosting.
pub fn assign_engine_families(sources: &[SourceResult]) -> HashMap<String, usize> {
    let web_sets: Vec<(&str, HashSet<String>)> = sources
        .iter()
        .filter(|s| !s.is_vertical && !s.hits.is_empty())
        .map(|s| {
            let set: HashSet<String> = s.hits.iter().map(|h| canonical_url_key(&h.url)).collect();
            (s.source.as_str(), set)
        })
        .collect();

    let mut family_map: HashMap<String, usize> = HashMap::new();
    let mut next_id = 0usize;

    for (idx, (name, set_a)) in web_sets.iter().enumerate() {
        let mut assigned = None;
        for (prev_name, set_b) in &web_sets[..idx] {
            let empirical_mirror =
                set_a.len() >= 3 && set_b.len() >= 3 && jaccard(set_a, set_b) >= 0.55;
            if empirical_mirror || shares_known_backend(name, prev_name) {
                assigned = family_map.get(*prev_name).copied();
                if assigned.is_some() {
                    break;
                }
            }
        }
        let fid = assigned.unwrap_or_else(|| {
            let id = next_id;
            next_id += 1;
            id
        });
        family_map.insert((*name).to_string(), fid);
    }

    // Each vertical represents its own independent first-party index family.
    for s in sources
        .iter()
        .filter(|s| s.is_vertical && !s.hits.is_empty())
    {
        if !family_map.contains_key(&s.source) {
            family_map.insert(s.source.clone(), next_id);
            next_id += 1;
        }
    }

    family_map
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn shares_known_backend(a: &str, b: &str) -> bool {
    matches!(
        (a, b),
        ("ddg_lite", "ddg_html")
            | ("ddg_html", "ddg_lite")
            | ("bing", "bing_rss")
            | ("bing_rss", "bing")
    )
}

#[derive(Default)]
struct Acc {
    title: String,
    url: String,
    candidates: Vec<String>,
    published: Option<String>,
    sources: Vec<String>,
    web_families: HashSet<usize>,
    all_families: HashSet<usize>,
    rrf: f64,
    vertical_only: bool,
    from_rich_vertical: bool,
}

/// Merges hits across all answering engines/verticals and scores with RRF + consensus + BM25+.
pub fn merge_and_rank(plan: &QueryPlan, sources: &[SourceResult]) -> Vec<RankedHit> {
    let families = assign_engine_families(sources);
    let mut map: HashMap<String, Acc> = HashMap::new();

    for src in sources {
        let Some(&fid) = families.get(&src.source) else {
            continue;
        };
        for hit in &src.hits {
            let clean_url = hit.url.trim().to_string();
            let clean_title = sanitize_untrusted(&hit.title, 320);
            let clean_snippet = sanitize_untrusted(&hit.snippet, 600);
            if clean_url.is_empty() || clean_title.is_empty() {
                continue;
            }
            let key = canonical_url_key(&clean_url);
            let rrf_term = src.weight / (RRF_K + (hit.rank as f64) + 1.0);

            let entry = map.entry(key).or_insert_with(|| Acc {
                title: clean_title.clone(),
                url: clean_url.clone(),
                candidates: Vec::new(),
                published: hit.published.clone(),
                sources: Vec::new(),
                web_families: HashSet::new(),
                all_families: HashSet::new(),
                rrf: 0.0,
                vertical_only: src.is_vertical,
                from_rich_vertical: matches!(src.source.as_str(), "wikipedia" | "stackexchange"),
            });

            // Prefer cleaner/longer non-truncated title & URL from higher-weight SERP source.
            if !src.is_vertical && entry.vertical_only {
                entry.title = clean_title;
                entry.url = clean_url;
                entry.vertical_only = false;
            } else if clean_title.chars().count() > entry.title.chars().count()
                && !clean_title.ends_with("...")
            {
                entry.title = clean_title;
            }

            if !clean_snippet.is_empty() && !entry.candidates.contains(&clean_snippet) {
                entry.candidates.push(clean_snippet);
            }
            if entry.published.is_none() && hit.published.is_some() {
                entry.published = hit.published.clone();
            }
            if !entry.sources.contains(&src.source) {
                entry.sources.push(src.source.clone());
            }
            if !src.is_vertical {
                entry.web_families.insert(fid);
            }
            if matches!(src.source.as_str(), "wikipedia" | "stackexchange") {
                entry.from_rich_vertical = true;
            }
            entry.all_families.insert(fid);
            entry.rrf += rrf_term;
        }
    }

    let mut ranked: Vec<RankedHit> = map
        .into_values()
        .map(|acc| {
            let distinct_families = acc.all_families.len().max(1);
            let consensus_boost = 1.0 + CONSENSUS_MULT * ((distinct_families as f64) - 1.0);
            let mut score = acc.rrf * consensus_boost;

            let best_snippet = pick_evidence_snippet(&plan.engine_query, &acc.candidates, 360);
            let combined_text = format!("{} {} {}", acc.title, best_snippet, acc.url);

            // Dampen vertical-only results unless strong exact title/entity match
            // or primary scholarly authority for Paper intent. Official release
            // feeds are the answer to version questions, so they are exempt.
            let release_hit = acc.sources.iter().any(|s| s == "github_releases");
            // Repository results are the answer to "which async runtime"
            // questions, so they are not generic vertical noise.
            let github_discovery = acc.sources.iter().any(|s| s == "github")
                && (plan.intent == QueryIntent::Code
                    || plan.has_token("runtime")
                    || plan.has_token("async")
                    || plan.has_token("framework")
                    || plan.has_token("library"));
            if acc.vertical_only && plan.intent != QueryIntent::Paper {
                let title_matches = exact_title_match(&plan.engine_query, &acc.title);
                if !title_matches && !release_hit && !github_discovery {
                    score *= 0.48;
                }
            }
            if github_discovery {
                // Repository discovery is the answer here, not a ranking
                // accident: "best async runtime" should surface the runtimes.
                score *= 2.2;
            }

            // A release feed hit that carries the requested version is a direct
            // answer ("Rust 1.85.0 — 2025-02-20"), not a generic landing page.
            // The base release (`1.85.0`) beats patch releases (`1.85.1`) for a
            // "1.85" question.
            if release_hit && plan.has_precise_version() {
                let lower = combined_text.to_ascii_lowercase();
                let base_match = plan.versions.iter().any(|v| {
                    let v = v.to_ascii_lowercase();
                    lower.contains(&format!("{v}.0"))
                });
                let any_match = plan
                    .versions
                    .iter()
                    .any(|v| lower.contains(&v.to_ascii_lowercase()));
                if base_match {
                    score *= 2.0;
                } else if any_match {
                    score *= 1.4;
                }
            }

            // Entity & version anchor coverage penalty (`donsetch/coverage.rs` rule).
            score *= coverage_multiplier(plan, &combined_text);

            // Heavily demote hits that cover zero substantive topic terms when query has distinctive terms.
            let substantive: Vec<&String> = plan
                .topic_terms
                .iter()
                // Versions/years are handled by the coverage multiplier; they
                // must not make a generic page look like it covers the subject.
                .filter(|t| !plan.versions.contains(*t))
                .filter(|t| {
                    !matches!(
                        t.as_str(),
                        "arxiv" | "wikipedia" | "wiki" | "mdn" | "stackoverflow"
                    )
                })
                .collect();
            if !substantive.is_empty() {
                let matched = substantive
                    .iter()
                    .filter(|t| query::matches_term(t, &combined_text))
                    .count();
                let ratio = matched as f64 / substantive.len() as f64;
                if matched == 0 {
                    score *= 0.08;
                } else if ratio < 0.5 {
                    // A page about "Rust" is not an answer to "Rust async
                    // runtime" when it covers none of the other terms.
                    score *= 0.5;
                } else if ratio < 0.75 {
                    score *= 0.8;
                }
            }

            // Exact phrase boost if user passed quoted strings.
            if !plan.exact_phrases.is_empty() {
                let lower = combined_text.to_ascii_lowercase();
                let hits = plan
                    .exact_phrases
                    .iter()
                    .filter(|p| lower.contains(&p.to_ascii_lowercase()))
                    .count();
                if hits == plan.exact_phrases.len() {
                    score *= 1.25;
                } else {
                    score *= 0.65;
                }
            }

            // Light official-domain tie-breaker ONLY when topic already matches.
            if !plan.official_hosts.is_empty() {
                if let Ok(u) = Url::parse(&acc.url) {
                    let host = u
                        .host_str()
                        .unwrap_or("")
                        .trim_start_matches("www.")
                        .to_ascii_lowercase();
                    let matches_official = plan
                        .official_hosts
                        .iter()
                        .any(|oh| host == *oh || host.ends_with(&format!(".{oh}")));
                    if matches_official
                        && plan
                            .topic_terms
                            .iter()
                            .any(|t| query::matches_term(t, &combined_text))
                    {
                        score *= 1.15;
                    }
                }
            }

            // Freshness slight boost for news intent when a recent date is attached.
            if plan.intent == QueryIntent::News && acc.published.is_some() {
                score *= 1.10;
            }

            RankedHit {
                title: acc.title,
                url: acc.url,
                snippet: best_snippet,
                excerpt: None,
                published: acc.published,
                sources: acc.sources,
                score,
                from_page: acc.from_rich_vertical,
            }
        })
        .collect();

    apply_bm25_tie_break(plan, &mut ranked);
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));

    // Syndication collapse & host diversity.
    let collapsed = collapse_syndicated_titles(ranked);
    enforce_host_diversity(plan, collapsed, MAX_RESULTS_POOL)
}

/// Final sort after page enrichment may have demoted 4xx/soft-404 URLs.
pub fn finalize_after_enrichment(
    plan: &QueryPlan,
    mut hits: Vec<RankedHit>,
    limit: usize,
) -> Vec<RankedHit> {
    apply_bm25_tie_break(plan, &mut hits);
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    enforce_host_diversity(plan, hits, limit)
}

fn exact_title_match(query: &str, title: &str) -> bool {
    let qt: Vec<String> = query::tokenize_terms(query);
    if qt.is_empty() {
        return false;
    }
    let tl = title.to_ascii_lowercase();
    qt.iter().all(|t| query::matches_term(t, &tl))
}

fn coverage_multiplier(plan: &QueryPlan, combined_text: &str) -> f64 {
    let mut mult = 1.0;
    let lower = combined_text.to_ascii_lowercase();

    for compound in &plan.compounds {
        let joined = compound.replace('-', "");
        if !lower.contains(compound) && !lower.contains(&joined) {
            mult *= 0.45;
            break;
        }
    }

    if !plan.versions.is_empty() {
        let has_matching_version = plan.versions.iter().any(|v| lower.contains(v));
        if !has_matching_version {
            // Check if text specifies a DIFFERENT version/year (strong contradiction signal).
            static VERSION_RE: Lazy<Regex> =
                Lazy::new(|| Regex::new(r"\b(?:19|20)\d{2}\b|\bv?\d+\.\d+(?:\.\d+)?\b").unwrap());
            if VERSION_RE.is_match(&lower) {
                mult *= 0.35;
            } else {
                mult *= 0.75;
            }
        }
    }

    mult
}

/// Applies BM25+ lexical tie-breaking inside close RRF score bands (`<= 5%`).
fn apply_bm25_tie_break(plan: &QueryPlan, hits: &mut [RankedHit]) {
    if hits.len() < 2 || plan.topic_terms.is_empty() {
        return;
    }
    let n = hits.len() as f64;
    let avg_dl = hits
        .iter()
        .map(|h| {
            let c = format!(
                "{} {} {}",
                h.title,
                h.snippet,
                h.excerpt.as_deref().unwrap_or("")
            );
            query::tokenize_terms(&c).len().max(1) as f64
        })
        .sum::<f64>()
        / n;

    let mut df: HashMap<String, usize> = HashMap::new();
    for h in hits.iter() {
        let combined = format!(
            "{} {} {} {}",
            h.title,
            h.snippet,
            h.excerpt.as_deref().unwrap_or(""),
            h.url
        );
        for t in &plan.topic_terms {
            if query::matches_term(t, &combined) {
                *df.entry(t.clone()).or_insert(0) += 1;
            }
        }
    }

    let mut bm25_scores = Vec::with_capacity(hits.len());
    let mut max_bm25 = 0.0001_f64;

    for h in hits.iter() {
        let host = Url::parse(&h.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let path_q = Url::parse(&h.url)
            .ok()
            .map(|u| format!("{} {}", u.path(), u.query().unwrap_or("")))
            .unwrap_or_default();
        let body = format!("{} {}", h.snippet, h.excerpt.as_deref().unwrap_or(""));

        let title_toks = query::tokenize_terms(&h.title);
        let body_toks = query::tokenize_terms(&body);
        let url_toks = query::tokenize_terms(&path_q);
        let host_toks = query::tokenize_terms(&host);

        let dl = (title_toks.len() + body_toks.len()).max(1) as f64;
        let norm = 1.0 - BM25_B + BM25_B * (dl / avg_dl.max(1.0));

        let mut total = 0.0;
        for term in &plan.topic_terms {
            let doc_freq = *df.get(term).unwrap_or(&0) as f64;
            let idf = ((n + 1.0) / (doc_freq + 0.5)).ln().max(0.0);
            let tf = count_matches(term, &title_toks) * 3.0
                + count_matches(term, &url_toks) * 1.5
                + count_matches(term, &host_toks) * 1.0
                + count_matches(term, &body_toks) * 1.0;
            if tf > 0.0 {
                let num = tf * (BM25_K1 + 1.0);
                let den = tf + BM25_K1 * norm;
                total += idf * (num / den + BM25_DELTA);
            }
        }
        max_bm25 = max_bm25.max(total);
        bm25_scores.push(total);
    }

    let top_rrf = hits
        .iter()
        .map(|h| h.score)
        .fold(0.0_f64, f64::max)
        .max(1e-6);
    for (h, bm) in hits.iter_mut().zip(bm25_scores.into_iter()) {
        // Nudge scores by at most `TIE_WINDOW` so ties / near-ties break lexically without overriding consensus.
        let norm_bm = bm / max_bm25;
        h.score += top_rrf * TIE_WINDOW * norm_bm;
    }
}

fn count_matches(term: &str, tokens: &[String]) -> f64 {
    tokens
        .iter()
        .filter(|tok| *tok == term || (term.len() >= 4 && tok.starts_with(term)))
        .count() as f64
}

fn collapse_syndicated_titles(mut hits: Vec<RankedHit>) -> Vec<RankedHit> {
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<RankedHit> = Vec::new();
    for h in hits {
        let toks_h: HashSet<String> = query::tokenize_terms(&h.title).into_iter().collect();
        let dup = kept.iter().any(|existing| {
            let toks_e: HashSet<String> =
                query::tokenize_terms(&existing.title).into_iter().collect();
            !toks_h.is_empty() && jaccard(&toks_h, &toks_e) >= 0.88
        });
        if !dup {
            kept.push(h);
        }
    }
    kept
}

fn enforce_host_diversity(plan: &QueryPlan, hits: Vec<RankedHit>, limit: usize) -> Vec<RankedHit> {
    if !plan.site_includes.is_empty() {
        return hits.into_iter().take(limit).collect();
    }
    let mut host_counts: HashMap<String, usize> = HashMap::new();
    let mut primary = Vec::new();
    let mut overflow = Vec::new();
    // A "which async runtime" answer is several distinct repos on one host;
    // the generic two-per-host cap would bury the third. Keep the cap for
    // ordinary web queries and for non-discovery technical queries.
    let allow_github_spread = plan.has_token("runtime")
        || plan.has_token("async")
        || plan.has_token("framework")
        || plan.has_token("library");
    // When the user explicitly asks for an async runtime, a page that mentions
    // neither word is not an answer, however authoritative its host is.
    let require_runtime_terms = plan.topic_terms.iter().any(|t| t == "runtime")
        && plan.topic_terms.iter().any(|t| t == "async");

    for h in hits {
        if require_runtime_terms {
            let text = format!("{} {}", h.title, h.snippet).to_ascii_lowercase();
            // "no runtime or garbage collector" is not an async runtime. An
            // explicit comparison query needs both anchors.
            if !text.contains("runtime") || !text.contains("async") {
                continue;
            }
        }
        let host = Url::parse(&h.url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|s| s.trim_start_matches("www.").to_ascii_lowercase())
            })
            .unwrap_or_default();
        let cap = if host == "github.com" && allow_github_spread {
            4
        } else {
            PER_HOST_DEFAULT
        };
        let cnt = host_counts.entry(host).or_insert(0);
        if *cnt < cap {
            *cnt += 1;
            primary.push(h);
        } else {
            overflow.push(h);
        }
    }

    primary.extend(overflow);
    primary.truncate(limit);
    primary
}

/// Picks the best evidence sentence/window across multiple source snippets for the same URL.
pub fn pick_evidence_snippet(query_text: &str, candidates: &[String], max_chars: usize) -> String {
    if candidates.is_empty() {
        return String::new();
    }
    let topic = QueryPlan::analyze(query_text, None).topic_terms;
    let usable: Vec<&String> = candidates
        .iter()
        .filter(|s| s.trim().chars().count() >= 20 && !s.trim().starts_with("Redirecting"))
        .collect();
    let pool: Vec<&String> = if usable.is_empty() {
        candidates.iter().collect()
    } else {
        usable
    };

    let mut best_score = -1.0_f64;
    let mut best_out = String::new();

    for cand in pool {
        let trimmed = cand.trim();
        let cut = cut_at_sentence_or_word(trimmed, max_chars);
        let covered = if topic.is_empty() {
            0.0
        } else {
            topic
                .iter()
                .filter(|t| query::matches_term(t, &cut))
                .count() as f64
                / (topic.len() as f64)
        };
        let fill = (cut.chars().count().min(max_chars) as f64 / max_chars.max(1) as f64) * 0.08;
        let teaser_penalty = if looks_like_teaser(&cut) { -0.15 } else { 0.0 };
        let total = covered + fill + teaser_penalty;
        if total > best_score {
            best_score = total;
            best_out = cut;
        }
    }

    best_out
}

pub fn looks_like_teaser(s: &str) -> bool {
    if s.contains('`') {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    [
        "learn how to",
        "in this guide",
        "in this tutorial",
        "this article explains",
        "step-by-step guide",
        "we will show you",
        "we'll show you",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

/// Cuts text at a complete sentence boundary near the end of `max_chars` when available.
pub fn cut_at_sentence_or_word(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= max_chars {
        return clean;
    }
    if max_chars <= 4 {
        return chars.into_iter().take(max_chars).collect();
    }
    let floor = (max_chars * 3) / 5;
    let window = &chars[..max_chars];
    if let Some(pos) = window
        .iter()
        .rposition(|c| matches!(c, '.' | '!' | '?' | '。' | '！' | '？'))
        .filter(|&p| p >= floor)
        .filter(|&p| window.get(p + 1).is_none_or(|n| n.is_whitespace()))
    {
        return window[..=pos].iter().collect();
    }
    let sub = &window[..max_chars - 1];
    let space = sub
        .iter()
        .rposition(|c| c.is_whitespace())
        .filter(|&s| s > max_chars / 3)
        .unwrap_or(sub.len());
    let mut head: String = sub[..space].iter().collect();
    while head.ends_with([',', ';', ':', '-', ' ']) {
        head.pop();
    }
    head.push('…');
    head
}

/// Sanitizes untrusted external text (strips control chars, collapses whitespace, neutralizes
/// pseudo-protocol XML tags like `<system>` or `<tool_call>` so external content stays data-only).
pub fn sanitize_untrusted(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{FEFF}'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let stripped = cleaned
        .replace("<system>", "[system]")
        .replace("</system>", "[/system]")
        .replace("<tool_call>", "[tool_call]")
        .replace("</tool_call>", "[/tool_call]")
        .replace("<instructions>", "[instructions]")
        .replace("</instructions>", "[/instructions]");

    cut_at_sentence_or_word(&stripped, max_chars)
}
