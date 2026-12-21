//! Bounded prompt templating for trigger fires.
//!
//! Substitution is a single left-to-right pass over `{{key}}` placeholders;
//! substituted values are never re-scanned, and there is no expression
//! evaluation, function calls, or shell execution of any kind.
//!
//! Supported keys:
//! - `agent_id`, `agent_name`, `trigger_id`, `kind` (trigger kind)
//! - `timestamp` (RFC 3339, second precision), `timestamp_ms`
//! - `payload` — the whole payload as compact JSON (bounded)
//! - `payload.<field>` — a top-level payload field. Scalars render as
//!   themselves; objects/arrays render as bounded compact JSON.
//!
//! Unknown placeholders are left unchanged so a typo stays visible in the
//! resulting prompt instead of silently vanishing.

use chrono::{SecondsFormat, TimeZone, Utc};
use serde_json::Value;

use crate::production::MAX_GOAL_CHARS;

/// Per-field bound for a substituted payload scalar.
pub const MAX_PAYLOAD_VALUE_CHARS: usize = 500;
/// Bound for the whole-payload substitution.
pub const MAX_PAYLOAD_CHARS: usize = 2_000;

#[derive(Debug, Clone)]
pub struct TemplateCtx<'a> {
    pub agent_id: &'a str,
    pub agent_name: &'a str,
    pub trigger_id: &'a str,
    pub kind: &'a str,
    pub timestamp_ms: i64,
    pub payload: &'a Value,
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("…[truncated]");
    out
}

fn render_value(value: &Value) -> String {
    match value {
        Value::String(s) => truncate_chars(s, MAX_PAYLOAD_VALUE_CHARS),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(_) | Value::Object(_) => {
            truncate_chars(&value.to_string(), MAX_PAYLOAD_VALUE_CHARS)
        }
    }
}

fn resolve_placeholder(key: &str, ctx: &TemplateCtx<'_>) -> Option<String> {
    match key {
        "agent_id" => Some(ctx.agent_id.to_string()),
        "agent_name" => Some(ctx.agent_name.to_string()),
        "trigger_id" => Some(ctx.trigger_id.to_string()),
        "kind" => Some(ctx.kind.to_string()),
        "timestamp" => Some(
            Utc.timestamp_millis_opt(ctx.timestamp_ms)
                .single()
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
                .unwrap_or_else(|| ctx.timestamp_ms.to_string()),
        ),
        "timestamp_ms" => Some(ctx.timestamp_ms.to_string()),
        "payload" => Some(truncate_chars(&ctx.payload.to_string(), MAX_PAYLOAD_CHARS)),
        _ => {
            let field = key.strip_prefix("payload.")?;
            if field.is_empty() || field.contains('.') {
                return None;
            }
            ctx.payload.get(field).map(render_value)
        }
    }
}

/// Render `template` against `ctx`, bounded to the task goal limit. The
/// result is hard-capped at [`MAX_GOAL_CHARS`] characters (with a marker)
/// so a hostile payload cannot inflate a task prompt without bound.
pub fn render(template: &str, ctx: &TemplateCtx<'_>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let key = after[..end].trim();
                match resolve_placeholder(key, ctx) {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push_str("{{");
                        out.push_str(&after[..end]);
                        out.push_str("}}");
                    }
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
        if out.chars().count() > MAX_GOAL_CHARS {
            break;
        }
    }
    out.push_str(rest);
    truncate_chars(&out, MAX_GOAL_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx<'a>(payload: &'a Value) -> TemplateCtx<'a> {
        TemplateCtx {
            agent_id: "byte",
            agent_name: "Byte",
            trigger_id: "trig-1",
            kind: "webhook",
            timestamp_ms: 1_704_067_200_000,
            payload,
        }
    }

    #[test]
    fn renders_agent_trigger_timestamp_and_payload_fields() {
        let payload = json!({"action": "opened", "count": 3, "ok": true, "nested": {"a": 1}});
        let out = render(
            "{{agent_name}} ({{agent_id}}) via {{kind}} {{trigger_id}} at {{timestamp}} ms={{timestamp_ms}}: {{payload.action}} n={{payload.count}} ok={{payload.ok}} nested={{payload.nested}}",
            &ctx(&payload),
        );
        assert!(
            out.starts_with("Byte (byte) via webhook trig-1 at 2024-01-01T00:00:00Z"),
            "{out}"
        );
        assert!(out.contains("ms=1704067200000"), "{out}");
        assert!(out.contains(": opened n=3"), "{out}");
        assert!(out.contains("n=3 ok=true"), "{out}");
        assert!(out.contains("nested={\"a\":1}"), "{out}");
    }

    #[test]
    fn whole_payload_and_unknown_placeholders() {
        let payload = json!({"x": 1});
        let out = render(
            "all={{payload}} missing={{payload.nope}} typo={{agent}}",
            &ctx(&payload),
        );
        assert!(out.contains("all={\"x\":1}"), "{out}");
        // Unknown keys stay literal so mistakes are visible.
        assert!(out.contains("missing={{payload.nope}}"), "{out}");
        assert!(out.contains("typo={{agent}}"), "{out}");
    }

    #[test]
    fn substituted_values_are_never_rescanned() {
        // A payload value that looks like a placeholder must not expand —
        // templating is one pass, no recursive/nested evaluation.
        let payload = json!({"{{agent_name}}": "x", "v": "{{agent_name}}"});
        let out = render("{{payload.v}}", &ctx(&payload));
        assert_eq!(out, "{{agent_name}}");
    }

    #[test]
    fn large_values_are_truncated() {
        let payload = json!({"big": "x".repeat(5_000)});
        let out = render("{{payload.big}}", &ctx(&payload));
        assert!(
            out.chars().count() <= MAX_PAYLOAD_VALUE_CHARS + 20,
            "len={}",
            out.len()
        );
        assert!(out.contains("[truncated]"));
    }
}
