//! Error type for every LLM call, plus the redaction helpers the transport
//! and the log lines depend on.
//!
//! The old client funnelled every failure into `String` and decided
//! retryability with `msg.contains("http 429")` (see `swarm/llm.rs:379`).
//! That made `is_retryable` a text search over error prose, which silently
//! rotted whenever a message was reworded. Here the failure mode *is* the
//! variant, so retry/failover policy is a `match`.

use std::fmt;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LlmError {
    /// 401/403, or a provider that explicitly rejected the credential.
    #[error("llm auth failed: {0}")]
    Auth(String),

    /// 429. `retry_after` is seconds parsed from `retry-after` when present.
    #[error("llm rate limited (retry after {retry_after:?}s): {detail}")]
    RateLimited {
        retry_after: Option<u64>,
        detail: String,
    },

    /// Connection failure, 5xx, or any other "try again" transport problem.
    #[error("llm transport error: {0}")]
    Transport(String),

    /// 400/413/422 - the request will never succeed as written.
    #[error("llm bad request: {0}")]
    BadRequest(String),

    /// 2xx with a body we could not make sense of.
    #[error("llm bad response: {0}")]
    BadResponse(String),

    #[error("llm request timed out: {0}")]
    Timeout(String),

    #[error("llm call cancelled: {0}")]
    Cancelled(String),

    #[error("llm model not found: {0}")]
    ModelNotFound(String),

    /// The provider explicitly rejected the image content (a text-only model,
    /// or a gateway that strips multimodal parts). This is a hard failure, not
    /// a retry: re-sending the same image cannot start working. The rendered
    /// message tells the user what to do instead of letting the agent fall
    /// back to OCR / text reads of the image file.
    #[error(
        "llm does not support image input: {0}; remove the image attachment or choose a vision-capable model"
    )]
    UnsupportedImage(String),

    #[error("llm content filtered: {0}")]
    ContentFiltered(String),

    #[error("llm internal error: {0}")]
    Internal(String),
}

impl LlmError {
    /// True when a retry (or a switch to a failover provider) can plausibly
    /// succeed.
    ///
    /// `Auth` is included on purpose: a 401 against the *primary* provider is
    /// frequently a stale key, and failing over to a provider whose key is
    /// still valid is the whole point of failover. Callers that retry against
    /// the *same* provider should gate on [`LlmError::status`] first so a
    /// bad key does not burn three attempts.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            LlmError::Auth(_)
                | LlmError::RateLimited { .. }
                | LlmError::Transport(_)
                | LlmError::Timeout(_)
        )
    }

    /// The HTTP status that produced this error, when one was involved.
    pub fn status(&self) -> Option<u16> {
        match self {
            LlmError::Auth(_) => Some(401),
            LlmError::RateLimited { .. } => Some(429),
            LlmError::ModelNotFound(_) => Some(404),
            LlmError::Timeout(_) => Some(408),
            LlmError::BadRequest(_)
            | LlmError::ContentFiltered(_)
            | LlmError::UnsupportedImage(_) => Some(400),
            LlmError::Transport(d) => scan_status(d),
            LlmError::BadResponse(_) | LlmError::Cancelled(_) | LlmError::Internal(_) => None,
        }
    }

    /// Build the right variant from an HTTP status + body. Shared by the
    /// non-streaming and streaming paths so the mapping cannot drift.
    pub fn from_status(status: u16, body: &str, retry_after: Option<u64>) -> Self {
        let detail = truncate(&redact_secrets(body), 600);
        match status {
            401 | 403 => LlmError::Auth(detail),
            408 => LlmError::Timeout(detail),
            413 | 422 => {
                if is_unsupported_image_error(&body.to_lowercase()) {
                    LlmError::UnsupportedImage(detail)
                } else {
                    LlmError::BadRequest(detail)
                }
            }
            429 => LlmError::RateLimited {
                retry_after,
                detail,
            },
            400 => {
                let lower = body.to_lowercase();
                if is_unsupported_image_error(&lower) {
                    LlmError::UnsupportedImage(detail)
                } else if lower.contains("model") && lower.contains("not") {
                    LlmError::ModelNotFound(detail)
                } else if lower.contains("safety")
                    || lower.contains("content filter")
                    || lower.contains("prohibited_content")
                {
                    LlmError::ContentFiltered(detail)
                } else {
                    LlmError::BadRequest(detail)
                }
            }
            404 => LlmError::ModelNotFound(detail),
            s if (500..600).contains(&s) => LlmError::Transport(format!("HTTP {s}: {detail}")),
            other => LlmError::BadResponse(format!("HTTP {other}: {detail}")),
        }
    }

    /// Map a reqwest failure onto a variant without leaking the URL (which can
    /// carry a `?key=` credential for Gemini-style providers).
    pub fn from_transport(err: &reqwest::Error) -> Self {
        if err.is_timeout() {
            return LlmError::Timeout(redact_secrets(&err.to_string()));
        }
        if err.is_connect() {
            return LlmError::Transport(redact_secrets(&err.to_string()));
        }
        LlmError::Transport(redact_secrets(&err.to_string()))
    }
}

/// A 400 that specifically says images/vision are not accepted.
///
/// Kept narrow on purpose: it needs a media word *and* a rejection word, so an
/// ordinary bad request (for example "unsupported parameter 'temperature'")
/// stays [`LlmError::BadRequest`]. Checked before the generic model-not-found
/// heuristic because "this model does not support image input" also contains
/// "model" and "not".
fn is_unsupported_image_error(lower: &str) -> bool {
    let mentions_media =
        lower.contains("image") || lower.contains("vision") || lower.contains("multimodal");
    let rejects = lower.contains("not supported")
        || lower.contains("unsupported")
        || lower.contains("does not support")
        || lower.contains("doesn't support")
        || lower.contains("cannot accept")
        || lower.contains("can't accept")
        || lower.contains("not accept")
        || lower.contains("only support")
        || lower.contains("only available");
    mentions_media && rejects
}

/// Pull a `HTTP <code>` back out of a formatted transport message.
fn scan_status(detail: &str) -> Option<u16> {
    let idx = detail.find("HTTP ")? + 5;
    let digits: String = detail[idx..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let mut cut = max;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}...", &s[..cut])
    }
}

/// Mask the query-string credentials some providers require inline
/// (`?key=...`, `&api_key=...`). Ported from `swarm/llm.rs:20` and widened to
/// also cover `access_token` / `token`, which is what Bedrock/Vertex gateways
/// and reverse proxies use.
pub fn redact_url(url: &str) -> String {
    let Some(q) = url.find('?') else {
        return url.to_string();
    };
    let (base, query) = url.split_at(q);
    let parts: Vec<String> = query[1..]
        .split('&')
        .map(|p| {
            let name = p.split('=').next().unwrap_or("");
            if is_secret_param(name) {
                format!("{name}=***")
            } else {
                p.to_string()
            }
        })
        .collect();
    format!("{base}?{}", parts.join("&"))
}

fn is_secret_param(name: &str) -> bool {
    ["key", "api_key", "apikey", "access_token", "token"]
        .iter()
        .any(|c| name.eq_ignore_ascii_case(c))
}

/// Scrub credential-shaped substrings out of free text (error bodies, log
/// lines). Providers do echo the offending key back in some validation
/// messages, so every externally-sourced string goes through here before it
/// reaches an error variant or a `tracing` field.
pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.split_inclusive('\n') {
        let (prefix, rest) = match line.find("Bearer ") {
            Some(i) => (&line[..i], &line[i..]),
            None => ("", line),
        };
        match rest.find("Bearer ") {
            Some(i) => {
                let token = &rest[i + 7..];
                let end = token
                    .find(|c: char| c.is_whitespace() || c == '"' || c == ',')
                    .unwrap_or(token.len());
                out.push_str(prefix);
                out.push_str(&rest[..i]);
                out.push_str("Bearer ***");
                out.push_str(&token[end..]);
            }
            None => out.push_str(line),
        }
    }
    out = mask_prefixed_tokens(&out, "sk-");
    out = mask_prefixed_tokens(&out, "sk-ant-");
    out = mask_prefixed_tokens(&out, "AIza");
    out = mask_prefixed_tokens(&out, "gsk_");
    out = mask_prefixed_tokens(&out, "xai-");
    redact_url(&out)
}

/// Replace every `<prefix>…` token with `<prefix>***`, stopping at whitespace
/// and JSON punctuation.
fn mask_prefixed_tokens(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(i) = rest.find(prefix) {
        let (head, tail) = rest.split_at(i);
        let token = &tail[prefix.len()..];
        let end = token
            .find(|c: char| c.is_whitespace() || c == '"' || c == ',' || c == '\'')
            .unwrap_or(token.len());
        if end == 0 {
            // Bare prefix with nothing after it: nothing to mask.
            out.push_str(head);
            out.push_str(prefix);
            rest = &tail[prefix.len()..];
            continue;
        }
        out.push_str(head);
        out.push_str(prefix);
        out.push_str("***");
        rest = &token[end..];
    }
    out.push_str(rest);
    out
}

impl fmt::Debug for PreparedRequestDebug<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedRequest")
            .field("url", &self.url)
            .field("method", &self.method)
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.as_str(),
                            if is_sensitive_header(k) {
                                "***"
                            } else {
                                v.as_str()
                            },
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .field("body", &self.body)
            .finish()
    }
}

pub(crate) fn is_sensitive_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "authorization"
        || n == "x-api-key"
        || n == "x-goog-api-key"
        || n == "api-key"
        || n.contains("token")
        || n.contains("secret")
}

pub(crate) struct PreparedRequestDebug<'a> {
    pub url: &'a str,
    pub method: super::types::Method,
    pub headers: &'a [(String, String)],
    pub body: &'a serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-ant-0123456789abcdefSECRET";

    #[test]
    fn redacts_query_credentials() {
        let out = redact_url("https://x/v1?key=abc&beta=1&api_key=def");
        assert!(!out.contains("abc"));
        assert!(!out.contains("def"));
        assert!(out.contains("beta=1"));
    }

    #[test]
    fn redacts_bearer_and_prefixed_tokens() {
        let raw = format!("401 unauthorized: Bearer {KEY} rejected; key={KEY}");
        let out = redact_secrets(&raw);
        assert!(!out.contains(KEY), "leaked: {out}");
        assert!(out.contains("Bearer ***"));
    }

    #[test]
    fn status_round_trip() {
        let e = LlmError::from_status(429, "slow down", Some(30));
        assert_eq!(e.status(), Some(429));
        assert!(e.is_retryable());
        let e = LlmError::from_status(500, "boom", None);
        assert_eq!(e.status(), Some(500));
        assert!(e.is_retryable());
        let e = LlmError::from_status(400, "max_tokens is too large", None);
        assert!(matches!(e, LlmError::BadRequest(_)));
        assert!(!e.is_retryable());
        let e = LlmError::from_status(400, "The model does not exist", None);
        assert!(matches!(e, LlmError::ModelNotFound(_)));
        let e = LlmError::from_status(400, "blocked by safety filter", None);
        assert!(matches!(e, LlmError::ContentFiltered(_)));
        assert!(!e.is_retryable());
    }

    /// A text-only provider rejection has to stay a first-class, actionable
    /// error. It was previously possible for this 400 to be misclassified as a
    /// missing model ("model ... not"), and a silent image drop looked like the
    /// agent choosing OCR over vision.
    #[test]
    fn unsupported_image_is_actionable_and_not_retryable() {
        for body in [
            "This model does not support image input",
            "Invalid value for 'image_url': image input is not supported",
            "inlineData is only supported by vision-capable models",
            "This model does not accept vision content",
        ] {
            for status in [400, 422] {
                let e = LlmError::from_status(status, body, None);
                assert!(
                    matches!(e, LlmError::UnsupportedImage(_)),
                    "{status} {body} mapped to {e:?}"
                );
                assert_eq!(e.status(), Some(400));
                assert!(!e.is_retryable(), "{body} must not be retried");
                let rendered = e.to_string();
                assert!(rendered.contains("vision-capable model"), "{rendered}");
            }
        }
    }

    #[test]
    fn ordinary_bad_requests_are_not_image_errors() {
        for body in [
            "unsupported parameter 'temperature'",
            "tool schema is malformed",
            "max_tokens is too large",
        ] {
            let e = LlmError::from_status(400, body, None);
            assert!(matches!(e, LlmError::BadRequest(_)), "{body} -> {e:?}");
        }
    }

    #[test]
    fn from_status_redacts_body() {
        let e = LlmError::from_status(400, &format!("bad key {KEY}"), None);
        assert!(!e.to_string().contains(KEY));
    }

    #[test]
    fn redact_is_idempotent() {
        let once = redact_secrets(&format!("Bearer {KEY}"));
        assert_eq!(once, redact_secrets(&once));
    }
}
