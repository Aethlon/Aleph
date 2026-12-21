//! Run-scoped holder for the native reasoning replay cache.
//!
//! [`native_replay`](super::native_replay) owns the exact details, their
//! bounds and the cache. This module only decides *which* cache a call sees:
//! one per run, installed as a task-local around the run body and dropped with
//! it. Nothing here is serialized, written to history or handed to the
//! renderer - opaque details and the credential digest stay in memory for the
//! lifetime of the run.
//!
//! Integration in `run_loop` (one wrapper, one call per finished turn):
//!
//! ```ignore
//! crate::llm::replay::with_native_replay(
//!     crate::llm::native_replay::NativeReplayCache::default(),
//!     async move { /* the run body */ },
//! ).await
//! ```
//!
//! and, right after a provider turn completes:
//!
//! ```ignore
//! crate::llm::replay::remember_response_reasoning(
//!     provider_id, endpoint_url, model, api_key.as_deref(), &response,
//! );
//! ```
//!
//! Replay needs no run-loop change: the OpenAI Chat Completions dialect looks
//! the details up itself while it builds the request.

use std::cell::RefCell;

use serde_json::Value;

use super::native_replay::{CredentialFingerprint, NativeReplayCache, ReplayScope};

tokio::task_local! {
    /// This run's cache. Installed by [`with_native_replay`]; there is no
    /// static state outside the task and no serialization.
    static NATIVE_REPLAY: RefCell<NativeReplayCache>;
}

/// Install the run-scoped cache for `future`.
///
/// Call once, around the run body in `run_loop`:
/// `with_native_replay(NativeReplayCache::default(), run_body()).await`.
pub async fn with_native_replay<T>(
    cache: NativeReplayCache,
    future: impl std::future::Future<Output = T>,
) -> T {
    NATIVE_REPLAY.scope(RefCell::new(cache), future).await
}

/// One turn's replay identity: provider, endpoint, model and a one-way
/// credential digest. The credential itself never enters the cache.
pub fn replay_scope(
    provider: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<&str>,
) -> ReplayScope {
    ReplayScope::new(provider, endpoint, model, credential_fingerprint(api_key))
}

/// SHA-256 of the credential, as hex - the same one-way value
/// `provider_models::credential_fingerprint` produces. Only the digest is
/// kept; the key is dropped.
fn credential_fingerprint(api_key: Option<&str>) -> CredentialFingerprint {
    let Some(key) = api_key.map(str::trim).filter(|key| !key.is_empty()) else {
        return CredentialFingerprint::anonymous();
    };
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(key.as_bytes());
    CredentialFingerprint::parse(hex::encode(digest))
        .unwrap_or_else(|_| CredentialFingerprint::anonymous())
}

/// Remember the completed reasoning details of one turn.
///
/// `details` must be the exact provider JSON - never text rebuilt from a
/// reasoning scalar. Returns `false` when no run scope is installed or the
/// cache rejected the value, so callers can stay silent outside a run.
pub fn remember_turn_reasoning(
    provider: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<&str>,
    first_tool_id: Option<&str>,
    details: Value,
) -> bool {
    let scope = replay_scope(provider, endpoint, model, api_key);
    NATIVE_REPLAY
        .try_with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.insert_for_turn(scope.clone(), first_tool_id, details);
            first_tool_id.is_some_and(|id| cache.get(&scope, id).is_some())
        })
        .unwrap_or(false)
}

/// Remember a finished provider turn's details, if it produced any.
///
/// This is the one call `run_loop` makes after a successful turn:
/// `remember_response_reasoning(provider_id, endpoint_url, model,
/// api_key.as_deref(), &response)`.
pub fn remember_response_reasoning(
    provider: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<&str>,
    response: &super::types::LlmResponse,
) -> bool {
    let Some(details) = response.reasoning_details.clone() else {
        return false;
    };
    remember_turn_reasoning(
        provider,
        endpoint,
        model,
        api_key,
        response.tool_calls.first().map(|call| call.id.as_str()),
        details,
    )
}

/// The exact details to replay on one assistant message.
///
/// Replay requires that the route declares `reasoning_details` *and* that this
/// run's cache holds a completed entry for the turn under the same provider,
/// endpoint, model, credential and first tool id. Anything else is `None`, so
/// opaque values can never cross models or credentials.
pub fn reasoning_details_for(
    provider: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<&str>,
    first_tool_id: Option<&str>,
) -> Option<Value> {
    // Only a turn that declared a call can be replayed; skip the catalog
    // lookup for everything else.
    let first_tool_id = first_tool_id?;
    if crate::provider_models::cached_reasoning_field(provider, Some(endpoint), model).as_deref()
        != Some("reasoning_details")
    {
        return None;
    }
    recall_turn_reasoning(provider, endpoint, model, api_key, Some(first_tool_id))
}

/// The details saved for this turn, if the run's cache has them under the
/// same provider, endpoint, model, credential and first tool id.
pub fn recall_turn_reasoning(
    provider: &str,
    endpoint: &str,
    model: &str,
    api_key: Option<&str>,
    first_tool_id: Option<&str>,
) -> Option<Value> {
    let scope = replay_scope(provider, endpoint, model, api_key);
    NATIVE_REPLAY
        .try_with(|cache| cache.borrow().get_for_turn(&scope, first_tool_id).cloned())
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ENDPOINT: &str = "https://opencode.ai/inference/go/v1";
    const MODEL: &str = "iceman-contributor-free";

    fn details() -> Value {
        json!([{ "type": "reasoning.text", "text": "x", "signature": "s" }])
    }

    #[tokio::test]
    async fn a_run_scope_holds_details_for_its_own_turn_only() {
        let cache = NativeReplayCache::default();
        let (hit, other_model, other_key, other_turn) = with_native_replay(cache, async {
            assert!(remember_turn_reasoning(
                "opencode-go",
                ENDPOINT,
                MODEL,
                Some("oc_sk_one"),
                Some("call_1"),
                details(),
            ));
            (
                recall_turn_reasoning(
                    "opencode-go",
                    ENDPOINT,
                    MODEL,
                    Some("oc_sk_one"),
                    Some("call_1"),
                ),
                recall_turn_reasoning(
                    "opencode-go",
                    ENDPOINT,
                    "another-model",
                    Some("oc_sk_one"),
                    Some("call_1"),
                ),
                recall_turn_reasoning(
                    "opencode-go",
                    ENDPOINT,
                    MODEL,
                    Some("oc_sk_two"),
                    Some("call_1"),
                ),
                recall_turn_reasoning(
                    "opencode-go",
                    ENDPOINT,
                    MODEL,
                    Some("oc_sk_one"),
                    Some("call_2"),
                ),
            )
        })
        .await;
        assert_eq!(hit, Some(details()));
        assert!(
            other_model.is_none(),
            "a model must not see another's details"
        );
        assert!(
            other_key.is_none(),
            "a credential must not see another's details"
        );
        assert!(other_turn.is_none(), "a turn must match its first tool id");
    }

    #[tokio::test]
    async fn the_cache_does_not_outlive_its_run() {
        with_native_replay(NativeReplayCache::default(), async {
            remember_turn_reasoning(
                "opencode-go",
                ENDPOINT,
                MODEL,
                None,
                Some("call_1"),
                details(),
            );
        })
        .await;
        let replayed = with_native_replay(NativeReplayCache::default(), async {
            recall_turn_reasoning("opencode-go", ENDPOINT, MODEL, None, Some("call_1"))
        })
        .await;
        assert!(replayed.is_none(), "a new run starts with an empty cache");
    }

    #[tokio::test]
    async fn outside_a_run_scope_nothing_is_cached_or_replayed() {
        assert!(!remember_turn_reasoning(
            "opencode-go",
            ENDPOINT,
            MODEL,
            None,
            Some("call_1"),
            details(),
        ));
        assert!(
            recall_turn_reasoning("opencode-go", ENDPOINT, MODEL, None, Some("call_1")).is_none()
        );
    }

    #[tokio::test]
    async fn a_completed_response_is_cached_under_its_first_tool_id() {
        use crate::llm::types::{LlmResponse, ToolCall};

        let response = LlmResponse {
            reasoning_details: Some(details()),
            tool_calls: vec![ToolCall::new("call_9", "view_file", json!({}))],
            ..Default::default()
        };
        let recalled = with_native_replay(NativeReplayCache::default(), async {
            assert!(remember_response_reasoning(
                "opencode-go",
                ENDPOINT,
                MODEL,
                None,
                &response,
            ));
            recall_turn_reasoning("opencode-go", ENDPOINT, MODEL, None, Some("call_9"))
        })
        .await;
        assert_eq!(recalled, Some(details()));
    }

    #[tokio::test]
    async fn an_undeclared_route_never_replays_even_with_a_cached_turn() {
        let replayed = with_native_replay(NativeReplayCache::default(), async {
            // The turn is cached, but the provider's payload declares no
            // reasoning field, so it must not be sent back.
            remember_turn_reasoning(
                "no-such-provider",
                ENDPOINT,
                MODEL,
                None,
                Some("call_1"),
                details(),
            );
            reasoning_details_for("no-such-provider", ENDPOINT, MODEL, None, Some("call_1"))
        })
        .await;
        assert!(replayed.is_none());
    }
}
