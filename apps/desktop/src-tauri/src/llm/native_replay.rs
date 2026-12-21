//! Native reasoning replay: an exact, bounded accumulator for provider
//! reasoning details plus a per-run in-memory cache.
//!
//! Why this exists (see `docs/ARK_IMPLEMENTATION_LEDGER.md` and the audit of
//! OpenCode at `b083f86ea60060b0c450abfdef9dda78c3eb6fb7`):
//!
//! * Some routes declare `compatibility.reasoning_field = reasoning_details`
//!   (`iceman-contributor-free` on OpenCode Go is the current case). The field
//!   is an array of provider-owned objects that may carry opaque `signature`,
//!   `format`, `id`, `index`, `data` and vendor extension fields. Only the
//!   provider can interpret them; HARU must replay them byte-for-byte (as JSON
//!   values) and must never rebuild them from text.
//! * Text alone is not enough: a signature can arrive in a later stream delta
//!   than the text it signs, and it is rejected if it is replayed against a
//!   different turn, model or credential.
//!
//! This module is deliberately storage-only:
//!
//! * it never persists anything (no serde on the cache types, no file or DB
//!   access, no statics);
//! * it never accepts or stores a raw credential - a [`ReplayScope`] holds a
//!   one-way [`CredentialFingerprint`] only;
//! * it never fabricates an entry. Unknown entry types are dropped, a
//!   conflicting signature discards replay, and an overflow discards replay.
//!
//! # Integration (history owner)
//!
//! Capture while streaming, before the turn is persisted:
//!
//! ```ignore
//! let mut accumulator = ReasoningDetailsAccumulator::default();
//! for delta in reasoning_detail_deltas {
//!     accumulator.push_delta(&delta); // reads delta["reasoning_details"]
//! }
//! let details = accumulator.into_details(); // None unless exact and complete
//! ```
//!
//! Persist on the assistant tool-call history entry only (never on the tool
//! result), with the field and the credential digest that produced it:
//!
//! ```ignore
//! if let Some(details) = details {
//!     entry["reasoning_details"] = details;
//!     entry["reasoning_field"] = json!("reasoning_details");
//!     entry["reasoning_credential"] = json!(fingerprint);
//! }
//! ```
//!
//! Replay after checking `provider_models::cached_reasoning_field(provider,
//! endpoint, model) == Some("reasoning_details")`:
//!
//! ```ignore
//! let scope = ReplayScope::new(provider, endpoint, model,
//!     CredentialFingerprint::parse(saved_fingerprint)?);
//! if let Some(details) = cache.get_for_turn(&scope, first_tool_id) {
//!     message["reasoning_details"] = details.clone();
//!     // do not also write reasoning_content over it
//! }
//! ```
//!
//! Create one [`NativeReplayCache`] per run, pass it by `&mut`, and drop it
//! with the run. It is not a static and it has no serialization.

use std::collections::{HashMap, VecDeque};

use serde_json::{Map, Value};

/// Serialized JSON size of one value, used for every bound in this module.
fn serialized_len(value: &Value) -> usize {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

fn is_blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Exact reasoning-details accumulator
// ---------------------------------------------------------------------------

/// Bounds for one accumulator. Every bound is a hard limit: crossing one
/// discards the whole capture rather than truncating an opaque value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccumulatorLimits {
    /// Maximum merged detail entries kept.
    pub max_entries: usize,
    /// Maximum total serialized bytes of the kept entries.
    pub max_bytes: usize,
    /// Maximum serialized bytes of a single incoming entry.
    pub max_entry_bytes: usize,
}

impl Default for AccumulatorLimits {
    fn default() -> Self {
        Self {
            max_entries: 64,
            max_bytes: 256 * 1024,
            max_entry_bytes: 64 * 1024,
        }
    }
}

/// The detail kinds both dialects emit (OpenRouter `reasoning.*` and Kimi
/// `summary` / `encrypted`). Anything else is dropped, never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetailKind {
    Text,
    Summary,
    Encrypted,
    KimiSummary,
    KimiEncrypted,
}

impl DetailKind {
    /// Opaque entries are never merged; text and summaries are.
    fn merges(self) -> bool {
        matches!(self, Self::Text | Self::Summary | Self::KimiSummary)
    }

    fn text_key(self) -> Option<&'static str> {
        match self {
            Self::Text => Some("text"),
            Self::Summary | Self::KimiSummary => Some("summary"),
            Self::Encrypted | Self::KimiEncrypted => None,
        }
    }
}

fn detail_kind(entry: &Map<String, Value>) -> Option<DetailKind> {
    match entry.get("type")?.as_str()? {
        "reasoning.text" => Some(DetailKind::Text),
        "reasoning.summary" => Some(DetailKind::Summary),
        "reasoning.encrypted" => Some(DetailKind::Encrypted),
        "summary" => Some(DetailKind::KimiSummary),
        "encrypted" => Some(DetailKind::KimiEncrypted),
        _ => None,
    }
}

/// Two observations of the same identity disagree. Mirrors OpenCode's
/// `conflictingReasoningDetails` (`openai-chat.ts` at b083f86).
fn conflicts(previous: &Map<String, Value>, current: &Map<String, Value>) -> bool {
    let value_conflict = ["id", "index", "format"]
        .iter()
        .any(|key| conflicting_value(previous.get(*key), current.get(*key)));
    if value_conflict {
        return true;
    }
    match (
        previous
            .get("signature")
            .and_then(Value::as_str)
            .filter(|signature| !signature.is_empty()),
        current
            .get("signature")
            .and_then(Value::as_str)
            .filter(|signature| !signature.is_empty()),
    ) {
        (Some(previous), Some(current)) => previous != current,
        _ => false,
    }
}

fn conflicting_value(previous: Option<&Value>, current: Option<&Value>) -> bool {
    match (previous, current) {
        (Some(previous), Some(current)) => {
            !previous.is_null() && !current.is_null() && previous != current
        }
        _ => false,
    }
}

/// Merge consecutive fragments of the same kind: concatenate the text or
/// summary, let the current fragment add fields, and keep the first non-empty
/// signature and format (a later delta may carry the signature for text that
/// streamed earlier).
fn merge_same_kind(
    previous: &Map<String, Value>,
    current: &Map<String, Value>,
    kind: DetailKind,
) -> Value {
    let mut merged = previous.clone();
    for (key, value) in current {
        merged.insert(key.clone(), value.clone());
    }
    if let Some(key) = kind.text_key() {
        let combined = format!(
            "{}{}",
            previous.get(key).and_then(Value::as_str).unwrap_or(""),
            current.get(key).and_then(Value::as_str).unwrap_or(""),
        );
        merged.insert(key.to_string(), Value::String(combined));
    }
    for key in ["signature", "format"] {
        if let Some(value) = previous.get(key).filter(|value| !is_blank(value)) {
            merged.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(merged)
}

/// Accumulates `reasoning_details` deltas into one exact entry list.
///
/// Every kept entry is the provider's object with unknown fields untouched.
/// The accumulator is safe to over-feed: an oversized or conflicting stream
/// makes [`details`](Self::details) return `None` instead of a partial value.
#[derive(Debug)]
pub struct ReasoningDetailsAccumulator {
    limits: AccumulatorLimits,
    entries: Vec<Value>,
    bytes: usize,
    observed: bool,
    overflowed: bool,
    conflicted: bool,
    dropped: usize,
}

impl Default for ReasoningDetailsAccumulator {
    fn default() -> Self {
        Self::new(AccumulatorLimits::default())
    }
}

impl ReasoningDetailsAccumulator {
    pub fn new(limits: AccumulatorLimits) -> Self {
        Self {
            limits,
            entries: Vec::new(),
            bytes: 0,
            observed: false,
            overflowed: false,
            conflicted: false,
            dropped: 0,
        }
    }

    /// Read one stream delta object and consume its `reasoning_details` array.
    /// A delta without that key is ignored.
    pub fn push_delta(&mut self, delta: &Value) {
        if let Some(details) = delta.get("reasoning_details") {
            self.push_details(details);
        }
    }

    /// Consume a `reasoning_details` value. Non-arrays and non-object entries
    /// are ignored (counted in [`dropped`](Self::dropped)).
    pub fn push_details(&mut self, details: &Value) {
        let Some(details) = details.as_array() else {
            return;
        };
        for entry in details {
            self.push_entry(entry.clone());
        }
    }

    fn push_entry(&mut self, entry: Value) {
        if self.overflowed || self.conflicted {
            self.dropped += 1;
            return;
        }
        let Some(object) = entry.as_object() else {
            self.dropped += 1;
            return;
        };
        let Some(kind) = detail_kind(object) else {
            self.dropped += 1;
            return;
        };
        let entry_len = serialized_len(&entry);
        if entry_len > self.limits.max_entry_bytes {
            self.discard_all();
            return;
        }

        if let Some(previous) = self.entries.last() {
            if let Some(previous_object) = previous.as_object() {
                if detail_kind(previous_object) == Some(kind) && kind.merges() {
                    if conflicts(previous_object, object) {
                        // Two different opaque identities for one entry: keep
                        // neither. Replaying both is invalid and picking one
                        // would fabricate.
                        self.conflicted = true;
                        return;
                    }
                    let previous_len = serialized_len(previous);
                    let merged = merge_same_kind(previous_object, object, kind);
                    let merged_len = serialized_len(&merged);
                    *self.entries.last_mut().expect("checked above") = merged;
                    self.bytes = self.bytes.saturating_sub(previous_len) + merged_len;
                    self.observed = true;
                    if self.bytes > self.limits.max_bytes {
                        self.discard_all();
                    }
                    return;
                }
            }
        }

        if self.entries.len() >= self.limits.max_entries
            || self.bytes.saturating_add(entry_len) > self.limits.max_bytes
        {
            self.discard_all();
            return;
        }
        self.bytes += entry_len;
        self.entries.push(entry);
        self.observed = true;
    }

    fn discard_all(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.overflowed = true;
    }

    /// The exact entries to replay, or `None` when nothing was observed, the
    /// capture overflowed, or two identities conflicted.
    pub fn details(&self) -> Option<&[Value]> {
        if !self.observed || self.overflowed || self.conflicted || self.entries.is_empty() {
            return None;
        }
        Some(&self.entries)
    }

    /// Owned form for persistence into a history entry.
    pub fn into_details(self) -> Option<Value> {
        self.details().map(|entries| Value::Array(entries.to_vec()))
    }

    pub fn reset(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.observed = false;
        self.overflowed = false;
        self.conflicted = false;
        self.dropped = 0;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Entries rejected as unknown or malformed.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn overflowed(&self) -> bool {
        self.overflowed
    }

    pub fn conflicted(&self) -> bool {
        self.conflicted
    }

    pub fn limits(&self) -> AccumulatorLimits {
        self.limits
    }
}

// ---------------------------------------------------------------------------
// Credential fingerprint
// ---------------------------------------------------------------------------

/// A one-way credential digest. The cache never sees the credential itself.
///
/// Build it from the existing digest helper
/// (`provider_models::credential_fingerprint`, SHA-256 hex) or from any
/// equivalent one-way value. [`parse`](Self::parse) rejects anything that is
/// not `anonymous` or 16-128 hex characters, so a raw API key cannot be stored
/// by accident.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CredentialFingerprint(String);

impl CredentialFingerprint {
    pub const ANONYMOUS: &'static str = "anonymous";

    /// Validate and normalize a fingerprint. `anonymous` is accepted for a
    /// provider that needs no key.
    pub fn parse(value: impl Into<String>) -> Result<Self, FingerprintError> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.eq_ignore_ascii_case(Self::ANONYMOUS) {
            return Ok(Self(Self::ANONYMOUS.to_string()));
        }
        let valid = (16usize..=128).contains(&trimmed.len())
            && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit());
        if valid {
            Ok(Self(trimmed.to_ascii_lowercase()))
        } else {
            Err(FingerprintError)
        }
    }

    pub fn anonymous() -> Self {
        Self(Self::ANONYMOUS.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The value handed to [`CredentialFingerprint::parse`] was not a digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FingerprintError;

impl std::fmt::Display for FingerprintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "credential fingerprint must be `anonymous` or 16-128 hex characters; \
             pass a one-way digest, never an API key",
        )
    }
}

impl std::error::Error for FingerprintError {}

// ---------------------------------------------------------------------------
// Per-run replay cache
// ---------------------------------------------------------------------------

/// Everything a replayed opaque value is allowed to be reused for. A mismatch
/// on any field is a cache miss, so details can never cross models, endpoints,
/// providers or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReplayScope {
    provider: String,
    endpoint: String,
    model: String,
    credential: CredentialFingerprint,
}

impl ReplayScope {
    pub fn new(
        provider: impl Into<String>,
        endpoint: impl Into<String>,
        model: impl Into<String>,
        credential: CredentialFingerprint,
    ) -> Self {
        Self {
            provider: provider.into().trim().to_string(),
            // A trailing slash is not a different endpoint.
            endpoint: endpoint.into().trim().trim_end_matches('/').to_string(),
            model: model.into().trim().to_string(),
            credential,
        }
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn credential(&self) -> &CredentialFingerprint {
        &self.credential
    }
}

/// Bounds for one run's cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheLimits {
    pub max_entries: usize,
    pub max_bytes: usize,
}

impl Default for CacheLimits {
    fn default() -> Self {
        Self {
            max_entries: 32,
            max_bytes: 512 * 1024,
        }
    }
}

#[derive(Debug, Default)]
struct ScopeCache {
    entries: HashMap<String, Value>,
    bytes: usize,
}

/// In-memory, bounded, FIFO replay cache keyed by the first tool id of a turn
/// and scoped to provider, endpoint, model and credential digest.
///
/// * One per run: create it in the run, pass `&mut`, drop it at the end.
/// * No persistence: the type is not `Serialize`, has no file or DB access and
///   holds no static state.
/// * No secrets: a scope only accepts a [`CredentialFingerprint`].
#[derive(Debug)]
pub struct NativeReplayCache {
    limits: CacheLimits,
    scopes: HashMap<ReplayScope, ScopeCache>,
    order: VecDeque<(ReplayScope, String)>,
    count: usize,
    bytes: usize,
}

impl Default for NativeReplayCache {
    fn default() -> Self {
        Self::new(CacheLimits::default())
    }
}

impl NativeReplayCache {
    pub fn new(limits: CacheLimits) -> Self {
        Self {
            limits,
            scopes: HashMap::new(),
            order: VecDeque::new(),
            count: 0,
            bytes: 0,
        }
    }

    /// Store exact details for one turn. `first_tool_id` is the id of the
    /// turn's first tool call - the stable name of the assistant message.
    ///
    /// Returns the previous value when the same key is replaced. A value larger
    /// than the whole cache, an empty id or `null` is rejected.
    pub fn insert(
        &mut self,
        scope: ReplayScope,
        first_tool_id: impl Into<String>,
        details: Value,
    ) -> Option<Value> {
        let first_tool_id = first_tool_id.into();
        if first_tool_id.is_empty() || details.is_null() || self.limits.max_entries == 0 {
            return None;
        }
        let size = serialized_len(&details);
        if size > self.limits.max_bytes {
            return None;
        }
        let replaced = {
            let scope_cache = self.scopes.entry(scope.clone()).or_default();
            match scope_cache.entries.insert(first_tool_id.clone(), details) {
                Some(previous) => {
                    let previous_size = serialized_len(&previous);
                    scope_cache.bytes = scope_cache.bytes.saturating_sub(previous_size) + size;
                    self.bytes = self.bytes.saturating_sub(previous_size) + size;
                    Some(previous)
                }
                None => {
                    scope_cache.bytes += size;
                    self.bytes += size;
                    self.count += 1;
                    self.order.push_back((scope, first_tool_id));
                    None
                }
            }
        };
        self.evict();
        replaced
    }

    /// Convenience for a turn whose first tool id may be absent (`ToolCall`
    /// ids are `Option<String>` in the harness type).
    pub fn insert_for_turn(
        &mut self,
        scope: ReplayScope,
        first_tool_id: Option<&str>,
        details: Value,
    ) -> Option<Value> {
        self.insert(scope, first_tool_id?, details)
    }

    pub fn get(&self, scope: &ReplayScope, first_tool_id: &str) -> Option<&Value> {
        self.scopes.get(scope)?.entries.get(first_tool_id)
    }

    pub fn get_for_turn(&self, scope: &ReplayScope, first_tool_id: Option<&str>) -> Option<&Value> {
        self.get(scope, first_tool_id?)
    }

    pub fn remove(&mut self, scope: &ReplayScope, first_tool_id: &str) -> Option<Value> {
        let (removed, empty) = {
            let scope_cache = self.scopes.get_mut(scope)?;
            let removed = scope_cache.entries.remove(first_tool_id)?;
            let size = serialized_len(&removed);
            scope_cache.bytes = scope_cache.bytes.saturating_sub(size);
            self.count = self.count.saturating_sub(1);
            self.bytes = self.bytes.saturating_sub(size);
            (removed, scope_cache.entries.is_empty())
        };
        if empty {
            self.scopes.remove(scope);
        }
        self.order
            .retain(|(entry_scope, id)| !(entry_scope == scope && id == first_tool_id));
        Some(removed)
    }

    /// Drop every scope except `keep`. Call it when the run switches model or
    /// credential so stale details cannot even be looked up.
    pub fn prune_except(&mut self, keep: &ReplayScope) {
        let dropped: Vec<ReplayScope> = self
            .scopes
            .keys()
            .filter(|scope| *scope != keep)
            .cloned()
            .collect();
        for scope in dropped {
            if let Some(scope_cache) = self.scopes.remove(&scope) {
                self.count = self.count.saturating_sub(scope_cache.entries.len());
                self.bytes = self.bytes.saturating_sub(scope_cache.bytes);
            }
        }
        self.order.retain(|(scope, _)| scope == keep);
    }

    pub fn clear(&mut self) {
        self.scopes.clear();
        self.order.clear();
        self.count = 0;
        self.bytes = 0;
    }

    fn evict(&mut self) {
        while self.count > self.limits.max_entries || self.bytes > self.limits.max_bytes {
            let Some((scope, first_tool_id)) = self.order.pop_front() else {
                break;
            };
            let empty = match self.scopes.get_mut(&scope) {
                Some(scope_cache) => {
                    if let Some(removed) = scope_cache.entries.remove(&first_tool_id) {
                        let size = serialized_len(&removed);
                        scope_cache.bytes = scope_cache.bytes.saturating_sub(size);
                        self.count = self.count.saturating_sub(1);
                        self.bytes = self.bytes.saturating_sub(size);
                    }
                    scope_cache.entries.is_empty()
                }
                None => false,
            };
            if empty {
                self.scopes.remove(&scope);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn scopes(&self) -> usize {
        self.scopes.len()
    }

    pub fn limits(&self) -> CacheLimits {
        self.limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CREDENTIAL_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const CREDENTIAL_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn scope(model: &str, credential: &str) -> ReplayScope {
        ReplayScope::new(
            "opencode-go",
            "https://opencode.ai/inference/go/openai/v1/",
            model,
            CredentialFingerprint::parse(credential).unwrap(),
        )
    }

    // -- accumulator ------------------------------------------------------

    #[test]
    fn merges_fragmented_text_and_keeps_a_late_signature() {
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_details(&json!([
            { "type": "reasoning.text", "text": "Hel", "index": 0 }
        ]));
        accumulator.push_details(&json!([
            {
                "type": "reasoning.text",
                "text": "lo",
                "signature": "sig-1",
                "format": "anthropic-claude-v1"
            }
        ]));

        assert_eq!(
            accumulator.into_details().unwrap(),
            json!([{
                "type": "reasoning.text",
                "text": "Hello",
                "index": 0,
                "signature": "sig-1",
                "format": "anthropic-claude-v1"
            }])
        );
    }

    #[test]
    fn keeps_unknown_fields_verbatim() {
        let entry = json!({
            "type": "reasoning.text",
            "text": "thinking",
            "signature": "opaque",
            "vendor_extension": { "nested": [1, 2, 3] }
        });
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_details(&json!([entry.clone()]));
        assert_eq!(
            accumulator.into_details().unwrap(),
            Value::Array(vec![entry])
        );
    }

    #[test]
    fn drops_unknown_entry_types_and_non_objects() {
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_delta(&json!({
            "reasoning_details": [
                { "type": "reasoning.mystery", "text": "drop" },
                42,
                { "type": "reasoning.text", "text": "keep" }
            ]
        }));
        assert_eq!(accumulator.dropped(), 2);
        assert_eq!(
            accumulator.into_details().unwrap(),
            json!([{ "type": "reasoning.text", "text": "keep" }])
        );
    }

    #[test]
    fn encrypted_entries_never_merge() {
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_details(&json!([
            { "type": "reasoning.encrypted", "data": "one" },
            { "type": "reasoning.encrypted", "data": "two" }
        ]));
        assert_eq!(
            accumulator.into_details().unwrap(),
            json!([
                { "type": "reasoning.encrypted", "data": "one" },
                { "type": "reasoning.encrypted", "data": "two" }
            ])
        );
    }

    #[test]
    fn a_conflicting_signature_discards_replay() {
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_details(&json!([
            { "type": "reasoning.text", "text": "a", "index": 0, "signature": "sig-1" }
        ]));
        accumulator.push_details(&json!([
            { "type": "reasoning.text", "text": "b", "index": 0, "signature": "sig-2" }
        ]));
        assert!(accumulator.conflicted());
        assert_eq!(accumulator.into_details(), None);
    }

    #[test]
    fn an_entry_overflow_discards_everything() {
        let limits = AccumulatorLimits {
            max_entries: 1,
            max_bytes: 10_000,
            max_entry_bytes: 10_000,
        };
        let mut accumulator = ReasoningDetailsAccumulator::new(limits);
        assert_eq!(accumulator.limits(), limits);
        accumulator.push_details(&json!([{ "type": "reasoning.text", "text": "a" }]));
        accumulator.push_details(&json!([{ "type": "reasoning.encrypted", "data": "b" }]));
        assert!(accumulator.overflowed());
        assert_eq!(accumulator.into_details(), None);
    }

    #[test]
    fn an_oversized_entry_discards_everything() {
        let limits = AccumulatorLimits {
            max_entries: 64,
            max_bytes: 10_000,
            max_entry_bytes: 8,
        };
        let mut accumulator = ReasoningDetailsAccumulator::new(limits);
        accumulator
            .push_details(&json!([{ "type": "reasoning.text", "text": "longer than eight" }]));
        assert!(accumulator.overflowed());
        assert_eq!(accumulator.into_details(), None);
    }

    #[test]
    fn a_non_array_delta_is_ignored_and_reset_starts_over() {
        let mut accumulator = ReasoningDetailsAccumulator::default();
        accumulator.push_details(&json!("not an array"));
        assert!(accumulator.details().is_none());

        accumulator.push_details(&json!([{ "type": "summary", "summary": "s" }]));
        assert!(accumulator.details().is_some());
        accumulator.reset();
        assert!(accumulator.is_empty());
        assert_eq!(accumulator.into_details(), None);
    }

    // -- credential fingerprint ------------------------------------------

    #[test]
    fn a_raw_api_key_is_rejected_as_a_fingerprint() {
        assert!(CredentialFingerprint::parse("sk-live-0123456789abcdef").is_err());
        assert!(CredentialFingerprint::parse("abc").is_err());
        assert!(CredentialFingerprint::parse(CREDENTIAL_A).is_ok());
        assert_eq!(
            CredentialFingerprint::parse("anonymous").unwrap(),
            CredentialFingerprint::anonymous()
        );
    }

    // -- replay cache -----------------------------------------------------

    #[test]
    fn a_hit_requires_the_whole_scope() {
        let mut cache = NativeReplayCache::default();
        let original = scope("iceman-contributor-free", CREDENTIAL_A);
        let details = json!([{ "type": "reasoning.text", "text": "x", "signature": "s" }]);
        assert!(cache
            .insert(original.clone(), "call_1", details.clone())
            .is_none());
        assert_eq!(original.provider(), "opencode-go");
        assert_eq!(
            original.endpoint(),
            "https://opencode.ai/inference/go/openai/v1"
        );
        assert_eq!(original.model(), "iceman-contributor-free");
        assert_eq!(original.credential().as_str(), CREDENTIAL_A);

        assert_eq!(cache.get(&original, "call_1"), Some(&details));
        assert!(cache
            .get(&scope("other-model", CREDENTIAL_A), "call_1")
            .is_none());
        assert!(cache
            .get(&scope("iceman-contributor-free", CREDENTIAL_B), "call_1")
            .is_none());
        let other_endpoint = ReplayScope::new(
            "opencode-go",
            "https://other.example/v1",
            "iceman-contributor-free",
            CredentialFingerprint::parse(CREDENTIAL_A).unwrap(),
        );
        assert!(cache.get(&other_endpoint, "call_1").is_none());
        let other_provider = ReplayScope::new(
            "openai",
            "https://opencode.ai/inference/go/openai/v1",
            "iceman-contributor-free",
            CredentialFingerprint::parse(CREDENTIAL_A).unwrap(),
        );
        assert!(cache.get(&other_provider, "call_1").is_none());
    }

    #[test]
    fn a_turn_is_keyed_by_its_first_tool_id() {
        let mut cache = NativeReplayCache::default();
        let scope = scope("iceman-contributor-free", CREDENTIAL_A);
        let details = json!([{ "type": "reasoning.text", "text": "x" }]);
        let _ = cache.insert_for_turn(scope.clone(), Some("call_1"), details.clone());

        assert_eq!(cache.get_for_turn(&scope, Some("call_1")), Some(&details));
        assert!(cache.get(&scope, "call_2").is_none());
        assert!(cache.get_for_turn(&scope, None).is_none());
        assert!(cache.insert_for_turn(scope, None, details).is_none());
    }

    #[test]
    fn the_oldest_entry_is_evicted_first() {
        let limits = CacheLimits {
            max_entries: 2,
            max_bytes: 1_000_000,
        };
        let mut cache = NativeReplayCache::new(limits);
        let scope = scope("iceman-contributor-free", CREDENTIAL_A);
        for id in ["call_1", "call_2", "call_3"] {
            let _ = cache.insert(
                scope.clone(),
                id,
                json!([{ "type": "summary", "summary": id }]),
            );
        }
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&scope, "call_1").is_none());
        assert!(cache.get(&scope, "call_2").is_some());
        assert!(cache.get(&scope, "call_3").is_some());
    }

    #[test]
    fn the_byte_bound_is_enforced() {
        let one = json!([{ "type": "reasoning.text", "text": "0123456789" }]);
        let limits = CacheLimits {
            max_entries: 100,
            max_bytes: serialized_len(&one) + 1,
        };
        let mut cache = NativeReplayCache::new(limits);
        assert_eq!(cache.limits(), limits);
        let scope = scope("iceman-contributor-free", CREDENTIAL_A);
        let _ = cache.insert(scope.clone(), "call_1", one.clone());
        let _ = cache.insert(scope.clone(), "call_2", one.clone());
        assert_eq!(cache.len(), 1, "the first entry is evicted by bytes");
        assert!(cache.get(&scope, "call_1").is_none());
        assert!(cache.get(&scope, "call_2").is_some());

        let long_text = "x".repeat(64);
        let too_large = json!([{ "type": "reasoning.text", "text": long_text }]);
        let mut tiny = NativeReplayCache::new(CacheLimits {
            max_entries: 10,
            max_bytes: 8,
        });
        assert!(tiny.insert(scope.clone(), "call_3", too_large).is_none());
        assert!(tiny.is_empty());
    }

    #[test]
    fn replacing_a_value_updates_the_byte_count() {
        let mut cache = NativeReplayCache::default();
        let scope = scope("iceman-contributor-free", CREDENTIAL_A);
        let first = json!([{ "type": "reasoning.text", "text": "short" }]);
        let second = json!([{ "type": "reasoning.text", "text": "a longer value" }]);
        let _ = cache.insert(scope.clone(), "call_1", first.clone());
        let replaced = cache.insert(scope.clone(), "call_1", second.clone());

        assert_eq!(replaced, Some(first));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&scope, "call_1"), Some(&second));
        assert_eq!(cache.bytes(), serialized_len(&second));
    }

    #[test]
    fn pruning_drops_every_other_scope() {
        let mut cache = NativeReplayCache::default();
        let keep = scope("iceman-contributor-free", CREDENTIAL_A);
        let drop = scope("iceman-contributor-free", CREDENTIAL_B);
        let _ = cache.insert(
            keep.clone(),
            "call_1",
            json!([{ "type": "summary", "summary": "a" }]),
        );
        let _ = cache.insert(
            drop.clone(),
            "call_2",
            json!([{ "type": "summary", "summary": "b" }]),
        );

        cache.prune_except(&keep);
        assert_eq!(cache.len(), 1);
        assert!(cache.get(&keep, "call_1").is_some());
        assert!(cache.get(&drop, "call_2").is_none());
        assert_eq!(cache.scopes(), 1);

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.scopes(), 0);
    }

    #[test]
    fn removing_one_entry_keeps_the_rest_and_the_byte_count() {
        let mut cache = NativeReplayCache::default();
        let scope = scope("iceman-contributor-free", CREDENTIAL_A);
        let kept = json!([{ "type": "summary", "summary": "keep" }]);
        let _ = cache.insert(
            scope.clone(),
            "call_1",
            json!([{ "type": "summary", "summary": "drop" }]),
        );
        let _ = cache.insert(scope.clone(), "call_2", kept.clone());

        assert!(cache.remove(&scope, "call_1").is_some());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&scope, "call_2"), Some(&kept));
        assert_eq!(cache.bytes(), serialized_len(&kept));
        assert!(cache.remove(&scope, "call_1").is_none());
    }
}
