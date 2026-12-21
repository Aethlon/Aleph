//! ARK parity fixtures: HARU wire serializers against OpenCode at a pin.
//!
//! # Scope
//!
//! Two behaviours the ARK programme is diagnosing:
//!
//! 1. **Responses tool continuity** - a tool call and its result must survive a
//!    round trip as `function_call` / `function_call_output` items whose
//!    `call_id` values pair, and a streamed call must become exactly one ready
//!    event.
//! 2. **`iceman-contributor-free` Chat Completions reasoning options** - the
//!    harness's `reasoning_effort` translation must reach the Chat Completions
//!    body unchanged for every supported level, and reasoning must replay as
//!    `reasoning_content` beside tool calls.
//!
//! The file is registered from the crate root (`lib.rs`) as
//! `mod ark_parity_tests;`. The inner `#[cfg(test)] mod parity` keeps it inert
//! in non-test builds whichever way the parent registers it.
//!
//! # Provenance
//!
//! HARU side (this working tree, 2026-12-15):
//! * `crate::llm::compat::build_request` - the production bridge from harness
//!   turn arguments to `LlmRequest`.
//! * `crate::llm::dialect::{OpenAiDialect, ResponsesDialect}` - the production
//!   HTTP body serializers, exercised through `Dialect::build`.
//! * `crate::provider_models::thinking_to_params` - the production
//!   thinking-mode/level -> vendor parameter map.
//!
//! OpenCode side: `anomalyco/opencode` pinned at
//! `b083f86ea60060b0c450abfdef9dda78c3eb6fb7` (bare checkout outside the repo;
//! read with `git show HEAD:<path>`):
//! * `packages/ai/test/provider/openai-responses.test.ts` - unit fixtures
//!   "prepares function call and function output input items", "preserves tool
//!   namespaces through streaming and history replay", "passes through custom
//!   OpenAI reasoning effort strings", "lowers reasoning mode and context into
//!   the reasoning object".
//! * `packages/ai/test/provider/openai-chat.test.ts` - unit fixtures "maps
//!   OpenAI provider options to Chat options", "passes through custom
//!   OpenAI-compatible reasoning effort strings", "replays canonical reasoning
//!   as OpenAI-compatible reasoning_content", "preserves normal assistant
//!   messages with reasoning alongside text or tool calls".
//! * `packages/ai/test/fixtures/recordings/openai-responses/openai-responses-gpt-5-5-tool-loop.json`
//!   (recorded 2026-12-08, model `gpt-5.5`, route `responses`) and
//!   `...-reasoning-continuation.json`.
//! * `packages/ai-rs/crates/opencode-ai/catalog/opencode.json` - `iceman-free`
//!   (the pin's spelling) is declared under `chat-completions` with
//!   `reasoning.supported: true` and no effort list.
//!
//! # Limits (read before trusting a green run)
//!
//! * OpenCode's fixtures are TypeScript/Effect tests and JSON cassettes. They
//!   are not executed here: their expected wire shapes are transcribed below
//!   as constants, and HARU's serialized output is asserted against them. A
//!   green run proves HARU matches the transcription, not that OpenCode still
//!   runs it.
//! * No socket, no provider, no credential. Requests are built with no API key,
//!   and nothing here contains or asserts an authorization header.
//! * HARU has no `previous_response_id` continuation: Responses requests always
//!   set `store: false` and replay the whole input. Only OpenCode's stateless
//!   replay is comparable; its incremental send (a checkpoint becomes
//!   `previous_response_id` plus only the new `function_call_output`) cannot be
//!   exercised by HARU today.
//! * HARU's Responses serializer emits `function_call` without the optional
//!   `id`, `status` or `namespace` fields OpenCode may carry. The tests compare
//!   only the shared continuity fields (`type`, `call_id`, `name`,
//!   `arguments`) and the exact `function_call_output` item.
//! * HARU deliberately does not replay Responses reasoning items (opaque
//!   provider ids / encrypted content). OpenCode replays them in stateless
//!   history. Only the `reasoning.effort` request option is compared.
//! * HARU's `reasoning` object carries only `effort`; OpenCode also lowers
//!   `summary`, `mode` and `context`.
//! * HARU's `thinking_to_params` accepts a closed level set and coerces an
//!   unknown level to `medium`; a custom effort only reaches the wire through
//!   `LlmRequest::extra` (tested).
//! * The recorded stream frames are verbatim `event:`/`data:` lines from the
//!   cassette for the function-call lifecycle. The closing `response.completed`
//!   frame is trimmed to its type/id/status/usage fields (the cassette also
//!   carries encrypted reasoning and tool usage) and is marked as trimmed.

#[cfg(test)]
mod parity {
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Map, Value};

    use crate::llm::compat;
    use crate::llm::dialect::{
        Dialect, DialectId, OpenAiDialect, PreparedRequest, ResponsesDialect, SseDecoder,
        StreamState,
    };
    use crate::llm::types::{
        ContentPart, FinishReason, LlmEvent, LlmMessage, LlmRequest, ProviderConfig, Role,
        ThinkingMode, ToolCall,
    };
    use crate::provider_models::thinking_to_params;
    use crate::swarm::llm::{ToolCallPayload, TurnStreamHooks, TurnToolHooks};

    /// OpenCode `/responses` fixture model: a Responses-only OpenCode Go model.
    const RESPONSES_MODEL: &str = "subq-savant-1.4-free";
    /// OpenCode Go model that serves Chat Completions only
    /// (`docs/ARK_IMPLEMENTATION_LEDGER.md` F3).
    const ICEMAN_MODEL: &str = "iceman-contributor-free";

    fn provider_cfg(id: &str, base: &str) -> ProviderConfig {
        // No key on purpose: these tests never touch auth, so no credential can
        // leak into a fixture or an assertion message.
        ProviderConfig::new(id).with_base_url(base)
    }

    fn chat(req: &LlmRequest) -> PreparedRequest {
        OpenAiDialect::new()
            .build(
                req,
                &provider_cfg(
                    "opencode-go",
                    "https://opencode.ai/inference/go/chat/completions",
                ),
            )
            .expect("Chat Completions request builds")
    }

    fn responses(req: &LlmRequest) -> PreparedRequest {
        ResponsesDialect::new()
            .build(
                req,
                &provider_cfg("opencode-go", "https://opencode.ai/inference/go/openai/v1"),
            )
            .expect("Responses request builds")
    }

    /// The production harness map for one effort level on OpenCode Go.
    fn effort(level: &str) -> Map<String, Value> {
        thinking_to_params("opencode-go", "on", level).expect("opencode-go maps reasoning levels")
    }

    /// A turn as `agent/run_loop.rs` builds it: compat bridge, thinking map in
    /// `extra`, no separate `ThinkingMode`.
    fn iceman(thinking: Option<&Map<String, Value>>) -> LlmRequest {
        compat::build_request(
            ICEMAN_MODEL,
            "be terse",
            &[],
            "hello",
            Some(64),
            Some(0.0),
            thinking,
            None,
        )
    }

    fn responses_turn(thinking: Option<&Map<String, Value>>) -> LlmRequest {
        compat::build_request(
            RESPONSES_MODEL,
            "be terse",
            &[],
            "hello",
            Some(64),
            None,
            thinking,
            None,
        )
    }

    fn items_of_type<'a>(input: &'a [Value], ty: &str) -> Vec<&'a Value> {
        input
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some(ty))
            .collect()
    }

    // =======================================================================
    // Routing premise
    // =======================================================================

    /// Why the split above: `iceman-contributor-free` is served over Chat
    /// Completions, while `muse-ember-1.1-free` / `subq-savant-1.4-free` are
    /// Responses-only (`docs/ARK_IMPLEMENTATION_LEDGER.md` F3). The route id is
    /// the only input to the dialect choice.
    #[test]
    fn model_families_map_to_the_expected_wire_dialects() {
        assert_eq!(
            DialectId::from_route("chat-completions"),
            Some(DialectId::OpenAi)
        );
        assert_eq!(
            DialectId::from_route("responses"),
            Some(DialectId::Responses)
        );
        assert_eq!(
            DialectId::from_route("messages"),
            Some(DialectId::Anthropic)
        );
        // Routes HARU lists but cannot run yet stay `None` instead of
        // silently falling back to Chat Completions.
        assert_eq!(DialectId::from_route("interactions"), None);
        assert_eq!(DialectId::from_route("generate-content"), None);
    }

    // =======================================================================
    // Responses tool continuity
    // =======================================================================

    /// OpenCode `openai-responses.test.ts` :: "prepares function call and
    /// function output input items" (b083f86) lowers one call and its result;
    /// its call item also carries `status: "completed"`, which HARU omits.
    #[test]
    fn responses_tool_round_trip_matches_opencode_function_items() {
        // No assistant text: OpenCode's fixture is exactly one call followed by
        // its output, so the whole input can be position-checked.
        let mut assistant = LlmMessage::assistant("");
        assistant.tool_calls = vec![ToolCall::new(
            "call_1",
            "lookup",
            json!({ "query": "weather" }),
        )];
        let req = LlmRequest::new(RESPONSES_MODEL, "")
            .with_max_output_tokens(64)
            .with_messages(vec![
                LlmMessage::user("What is the weather?"),
                assistant,
                LlmMessage::tool_result("call_1", r#"{"forecast":"sunny"}"#),
            ]);

        let prepared = responses(&req);
        let body = &prepared.body;
        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 3, "user, call, output: {input:?}");
        assert_eq!(input[1]["type"], "function_call");
        assert_eq!(input[2]["type"], "function_call_output");

        let calls = items_of_type(input, "function_call");
        assert_eq!(calls.len(), 1, "one call item: {input:?}");
        assert_eq!(calls[0]["call_id"], "call_1");
        assert_eq!(calls[0]["name"], "lookup");
        // Responses transports arguments as a JSON *string*, like Chat
        // Completions does for tool_calls[].function.arguments.
        let arguments = calls[0]["arguments"]
            .as_str()
            .expect("arguments must be a JSON string, not an object");
        assert_eq!(
            serde_json::from_str::<Value>(arguments).unwrap(),
            json!({ "query": "weather" })
        );
        // OpenCode also emits `status: "completed"`; HARU does not. Only the
        // shared continuity fields are asserted above.
        assert!(calls[0].get("status").is_none(), "{:?}", calls[0]);

        let outputs = items_of_type(input, "function_call_output");
        assert_eq!(outputs.len(), 1, "one output item: {input:?}");
        assert_eq!(
            outputs[0],
            &json!({
                "type": "function_call_output",
                "call_id": "call_1",
                "output": r#"{"forecast":"sunny"}"#,
            }),
            "the output item is byte-for-byte the OpenCode shape"
        );

        // Stateless replay, like the recorded tool loop's second request.
        assert_eq!(body["store"], false);
        assert!(body.get("previous_response_id").is_none());
    }

    /// OpenCode lowers every tool call with `call_id: part.id` and every tool
    /// result with `call_id: part.id` (`packages/ai/src/protocols/open-responses.ts`
    /// at b083f86, `lowerToolCall` / the `function_call_output` push). Parallel
    /// calls therefore pair by id, in order.
    #[test]
    fn responses_parallel_tool_calls_keep_declared_call_ids() {
        let mut assistant = LlmMessage::assistant("");
        assistant.tool_calls = vec![
            ToolCall::new("call_1", "first", json!({ "a": 1 })),
            ToolCall::new("call_2", "second", json!({ "b": 2 })),
        ];
        let req = LlmRequest::new(RESPONSES_MODEL, "")
            .with_max_output_tokens(64)
            .with_messages(vec![
                LlmMessage::user("go"),
                assistant,
                LlmMessage::tool_result("call_1", "one"),
                LlmMessage::tool_result("call_2", "two"),
            ]);

        let body = responses(&req).body;
        assert_eq!(
            body["input"],
            json!([
                { "role": "user", "content": [{ "type": "input_text", "text": "go" }] },
                {
                    "type": "function_call",
                    "call_id": "call_1",
                    "name": "first",
                    "arguments": "{\"a\":1}",
                },
                {
                    "type": "function_call",
                    "call_id": "call_2",
                    "name": "second",
                    "arguments": "{\"b\":2}",
                },
                { "type": "function_call_output", "call_id": "call_1", "output": "one" },
                { "type": "function_call_output", "call_id": "call_2", "output": "two" },
            ]),
            "declaration order and result pairing must survive"
        );

        // Every result answers a declared call, exactly once.
        let input = body["input"].as_array().unwrap();
        let declared: Vec<&str> = items_of_type(input, "function_call")
            .iter()
            .map(|item| item["call_id"].as_str().unwrap())
            .collect();
        let answered: Vec<&str> = items_of_type(input, "function_call_output")
            .iter()
            .map(|item| item["call_id"].as_str().unwrap())
            .collect();
        assert_eq!(declared, vec!["call_1", "call_2"]);
        assert_eq!(answered, declared);
    }

    /// Recorded fixture: `openai-responses-gpt-5-5-tool-loop.json`,
    /// interaction 2 (the follow-up after the tool ran). Its request replays
    /// the call and the new output because `store` is false; OpenCode's call
    /// item also carries `id` and `status`, which HARU omits.
    #[test]
    fn responses_recorded_tool_loop_replays_the_same_core_items() {
        const CALL_ID: &str = "call_6cb82091500d42829687ed0f57f54610";
        const RECORDED_ARGUMENTS: &str = r#"{"city":"Paris"}"#;
        const RECORDED_OUTPUT: &str = r#"{"temperature":22,"condition":"sunny"}"#;

        let mut assistant = LlmMessage::assistant("");
        assistant.tool_calls = vec![ToolCall::new(
            CALL_ID,
            "get_weather",
            json!({ "city": "Paris" }),
        )];
        let req = LlmRequest::new(RESPONSES_MODEL, "")
            .with_max_output_tokens(80)
            .with_messages(vec![
                LlmMessage::user("What is the weather in Paris?"),
                assistant,
                LlmMessage::tool_result(CALL_ID, RECORDED_OUTPUT),
            ]);

        let body = responses(&req).body;
        let input = body["input"].as_array().unwrap();

        let calls = items_of_type(input, "function_call");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["call_id"], CALL_ID);
        assert_eq!(calls[0]["name"], "get_weather");
        assert_eq!(calls[0]["arguments"].as_str(), Some(RECORDED_ARGUMENTS));

        let outputs = items_of_type(input, "function_call_output");
        assert_eq!(outputs.len(), 1);
        assert_eq!(
            outputs[0],
            &json!({
                "type": "function_call_output",
                "call_id": CALL_ID,
                "output": RECORDED_OUTPUT,
            })
        );
    }

    /// Recorded fixture: the function-call lifecycle frames from
    /// `openai-responses-gpt-5-5-tool-loop.json`, interaction 1. The delta and
    /// done frames are verbatim; the closing completion frame is trimmed (see
    /// the constant below). Folding them must yield one call and exactly one
    /// ready event.
    #[test]
    fn responses_recorded_function_call_stream_emits_one_ready_event() {
        let mut state = StreamState::new();
        let mut decoder = SseDecoder::new();
        let dialect = ResponsesDialect::new();
        let payload = format!("{RECORDED_FUNCTION_CALL_FRAMES}{RECORDED_COMPLETION_FRAME_TRIMMED}");
        for event in decoder.push(payload.as_bytes()) {
            dialect
                .apply_stream_event(&mut state, event)
                .expect("recorded frame applies");
        }
        for event in decoder.finish() {
            dialect
                .apply_stream_event(&mut state, event)
                .expect("recorded tail applies");
        }

        let events = state.take_pending_events();
        let ready: Vec<&ToolCall> = events
            .iter()
            .filter_map(|event| match event {
                LlmEvent::ToolCallReady(call) => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(ready.len(), 1, "one ready event per call: {events:?}");
        assert_eq!(
            ready[0].id, "call_6cb82091500d42829687ed0f57f54610",
            "call_id from output_item.added is the continuity id"
        );
        assert_eq!(ready[0].name, "get_weather");
        assert_eq!(ready[0].arguments, json!({ "city": "Paris" }));

        // The same events through the production hook bridge deliver the
        // payload once and only once.
        let seen = Arc::new(Mutex::new(Vec::<ToolCallPayload>::new()));
        let sink = seen.clone();
        let tool_hooks = TurnToolHooks {
            on_tool_call: Some(Arc::new(move |payload: &ToolCallPayload| {
                sink.lock().expect("hook lock").push(payload.clone());
            })),
        };
        let text_hooks = TurnStreamHooks::default();
        for event in &events {
            compat::forward_event_with_tool_hooks(event, &text_hooks, Some(&tool_hooks));
        }
        let seen = seen.lock().unwrap();
        assert_eq!(
            seen.len(),
            1,
            "finish/completed must not duplicate: {seen:?}"
        );
        assert_eq!(
            seen[0].id.as_deref(),
            Some("call_6cb82091500d42829687ed0f57f54610")
        );
        assert_eq!(seen[0].arguments, json!({ "city": "Paris" }));

        let response = state.into_response();
        assert_eq!(response.finish_reason, FinishReason::ToolUse);
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "get_weather");
    }

    /// Production history JSON from `agent/run_loop.rs`: the assistant entry
    /// stores the serialized `ToolCallPayload` in `content` (beside `text`,
    /// `turn_start`, `reasoning_content`) and the observation is a user entry
    /// with the `Tool <name> result:` prefix plus an explicit `tool_call_id`.
    ///
    /// OpenCode lowers the same round trip to native Responses items
    /// (`openai-responses.test.ts` :: "prepares function call and function
    /// output input items", b083f86): `function_call.call_id` and
    /// `function_call_output.call_id` carry the id, and `arguments` is a JSON
    /// string.
    #[test]
    fn responses_compat_history_keeps_native_tool_call_ids() {
        let history = vec![
            json!({ "role": "user", "content": "What is the weather in Paris?" }),
            json!({
                "role": "assistant",
                "content": "{\"id\":\"call_1\",\"name\":\"lookup\",\"arguments\":{\"query\":\"weather\"}}",
                "text": "Reading the weather.",
                "turn_start": true,
                "reasoning_content": "",
            }),
            json!({
                "role": "user",
                "content": "Tool lookup result:\n{\"forecast\":\"sunny\"}",
                "tool_call_id": "call_1",
            }),
        ];
        // Empty trailing prompt: the history already ends on the observation,
        // as it does when the loop continues after a tool batch.
        let req = compat::build_request(
            RESPONSES_MODEL,
            "",
            &history,
            "",
            Some(64),
            None,
            None,
            None,
        );
        let body = responses(&req).body;
        let input = body["input"].as_array().expect("input array");

        let declared: Value =
            serde_json::from_str(history[1]["content"].as_str().unwrap()).unwrap();
        let calls = items_of_type(input, "function_call");
        let outputs = items_of_type(input, "function_call_output");
        assert_eq!(calls.len(), 1, "one native call: {input:?}");
        assert_eq!(outputs.len(), 1, "one native output: {input:?}");
        assert_eq!(calls[0]["call_id"], declared["id"], "call id on the wire");
        assert_eq!(
            outputs[0]["call_id"], history[2]["tool_call_id"],
            "result id on the wire"
        );
        assert_eq!(
            calls[0]["call_id"], outputs[0]["call_id"],
            "the pair must match"
        );
        assert_eq!(calls[0]["name"], "lookup");
        assert_eq!(
            serde_json::from_str::<Value>(calls[0]["arguments"].as_str().unwrap()).unwrap(),
            declared["arguments"],
            "arguments survive as a JSON string"
        );
        assert_eq!(outputs[0]["output"], "{\"forecast\":\"sunny\"}");
    }

    /// Limit: OpenCode replays reasoning items (with encrypted content) in a
    /// stateless tool loop; HARU does not, because the encrypted state cannot
    /// be reconstructed from plain text. The tool items still pair.
    #[test]
    fn responses_does_not_replay_reasoning_items() {
        let mut assistant = LlmMessage::parts(
            Role::Assistant,
            vec![ContentPart::Thinking("hidden".into())],
        );
        assistant.tool_calls = vec![ToolCall::new("call_1", "lookup", json!({}))];
        let req = LlmRequest::new(RESPONSES_MODEL, "")
            .with_max_output_tokens(64)
            .with_messages(vec![
                LlmMessage::user("go"),
                assistant,
                LlmMessage::tool_result("call_1", "ok"),
            ]);
        let body = responses(&req).body;
        let input = body["input"].as_array().unwrap();
        assert!(
            items_of_type(input, "reasoning").is_empty(),
            "plain-text thinking is not replayable reasoning state: {input:?}"
        );
        assert_eq!(items_of_type(input, "function_call").len(), 1);
        assert_eq!(items_of_type(input, "function_call_output").len(), 1);
    }

    // =======================================================================
    // Responses reasoning options
    // =======================================================================

    /// OpenCode `openai-responses.test.ts` at b083f86 lowers a native effort
    /// into `reasoning.effort`; the recorded tool loop sends
    /// `reasoning: {"effort":"medium","summary":"auto"}`. HARU's harness map
    /// must survive the compat bridge and land under `reasoning`, never at the
    /// top level, for every level it accepts - including `max`.
    #[test]
    fn responses_reasoning_effort_levels_match_opencode_effort_strings() {
        for level in ["none", "low", "medium", "high", "xhigh", "max"] {
            let params = effort(level);
            assert_eq!(params.len(), 1);
            assert_eq!(params.get("reasoning_effort"), Some(&json!(level)));

            let body = responses(&responses_turn(Some(&params))).body;
            assert_eq!(body["reasoning"]["effort"], level, "body: {body}");
            assert!(
                body.get("reasoning_effort").is_none(),
                "Chat Completions key must not also be sent: {body}"
            );
            // HARU does not request a summary; the OpenCode recording does.
            assert!(body["reasoning"].get("summary").is_none());
        }
    }

    /// OpenCode `openai-responses.test.ts` :: "passes through custom OpenAI
    /// reasoning effort strings" expects `reasoning: { effort: "experimental" }`
    /// exactly. HARU's serializer produces the same object when the caller puts
    /// the custom string in `extra`.
    #[test]
    fn responses_custom_reasoning_effort_passes_through() {
        let mut custom = Map::new();
        custom.insert("reasoning_effort".to_string(), json!("experimental"));
        let body = responses(&responses_turn(Some(&custom))).body;
        assert_eq!(body["reasoning"], json!({ "effort": "experimental" }));
    }

    /// Off is an explicit `"none"`; auto omits the whole object. OpenCode's
    /// native option lowering omits `reasoning` when no effort is requested.
    #[test]
    fn responses_reasoning_off_is_none_and_auto_is_omitted() {
        let off = thinking_to_params("opencode-go", "off", "").unwrap();
        let body = responses(&responses_turn(Some(&off))).body;
        assert_eq!(body["reasoning"], json!({ "effort": "none" }));

        let body = responses(&responses_turn(None)).body;
        assert!(body.get("reasoning").is_none(), "body: {body}");
    }

    // =======================================================================
    // iceman: Chat Completions reasoning options
    // =======================================================================

    /// OpenCode `openai-chat.test.ts` at b083f86: `native.reasoningEffort`
    /// becomes a top-level `reasoning_effort` on the Chat Completions body
    /// ("maps OpenAI provider options to Chat options": `max` -> `max`), and a
    /// custom string is passed through. `iceman-contributor-free` is a
    /// Chat Completions model, so the harness map must arrive verbatim and
    /// must not be nested under a `reasoning` object.
    #[test]
    fn iceman_chat_reasoning_effort_levels_are_top_level() {
        for level in ["none", "low", "medium", "high", "xhigh", "max"] {
            let params = effort(level);
            let prepared = chat(&iceman(Some(&params)));
            assert!(
                prepared.url.ends_with("/chat/completions"),
                "iceman runs on the Chat Completions route: {}",
                prepared.url
            );
            assert_eq!(
                prepared.body["reasoning_effort"], level,
                "body: {}",
                prepared.body
            );
            assert!(
                prepared.body.get("reasoning").is_none(),
                "the Responses-only reasoning object must not appear: {}",
                prepared.body
            );
        }
    }

    /// Off is `"none"`, whether the mode or the level says off - the harness
    /// sends the disabled form instead of omitting the parameter, because some
    /// vendors default reasoning on.
    #[test]
    fn iceman_chat_reasoning_off_sends_none() {
        let by_mode = thinking_to_params("opencode-go", "off", "").unwrap();
        assert_eq!(
            chat(&iceman(Some(&by_mode))).body["reasoning_effort"],
            "none"
        );

        let by_level = thinking_to_params("opencode-go", "on", "off").unwrap();
        assert_eq!(
            chat(&iceman(Some(&by_level))).body["reasoning_effort"],
            "none"
        );
    }

    /// OpenCode forwards any custom effort string. HARU's harness translator
    /// accepts a closed set and coerces an unknown level to `medium`; the raw
    /// string still reaches the wire when a caller puts it in `extra` (which
    /// the dialect merges last). Both halves are documented here.
    #[test]
    fn iceman_chat_custom_effort_needs_extra_to_match_opencode() {
        let coerced = thinking_to_params("opencode-go", "on", "experimental").unwrap();
        assert_eq!(coerced.get("reasoning_effort"), Some(&json!("medium")));

        let direct = iceman(None).with_extra(json!({ "reasoning_effort": "experimental" }));
        assert_eq!(chat(&direct).body["reasoning_effort"], "experimental");
    }

    /// `extra` is merged after the dialect's own reasoning inference, so the
    /// harness map (passed through `extra`) wins over the budget-derived
    /// effort - it is applied once, never twice.
    #[test]
    fn iceman_chat_extra_wins_over_budget_effort() {
        let budgeted = iceman(None).with_thinking(ThinkingMode::On {
            budget_tokens: 16_384,
        });
        assert_eq!(chat(&budgeted).body["reasoning_effort"], "high");

        let params = effort("max");
        let both = iceman(Some(&params)).with_thinking(ThinkingMode::On {
            budget_tokens: 16_384,
        });
        assert_eq!(chat(&both).body["reasoning_effort"], "max");
    }

    /// Without a thinking level, iceman's Chat Completions body carries no
    /// reasoning field at all - matching OpenCode, which only adds the option
    /// when the caller asks for it.
    #[test]
    fn iceman_chat_without_thinking_has_no_reasoning_fields() {
        let body = chat(&iceman(None)).body;
        for key in ["reasoning", "reasoning_effort", "thinking"] {
            assert!(body.get(key).is_none(), "unexpected {key}: {body}");
        }
    }

    /// OpenCode `openai-chat.test.ts` :: "replays canonical reasoning as
    /// OpenAI-compatible reasoning_content" expects exactly
    /// `{role:"assistant", content:"Hello", reasoning_content:"thinking"}`.
    #[test]
    fn iceman_chat_replays_reasoning_as_reasoning_content() {
        let req = LlmRequest::new(ICEMAN_MODEL, "").with_messages(vec![LlmMessage::parts(
            Role::Assistant,
            vec![
                ContentPart::Thinking("thinking".into()),
                ContentPart::Text("Hello".into()),
            ],
        )]);
        assert_eq!(
            chat(&req).body["messages"],
            json!([{ "role": "assistant", "content": "Hello", "reasoning_content": "thinking" }])
        );
    }

    /// OpenCode `openai-chat.test.ts` :: "preserves normal assistant messages
    /// with reasoning alongside text or tool calls" (b083f86) asserts the same
    /// four messages below. Its `tool_calls[0]` also carries
    /// `extra_content: undefined`, which JSON drops.
    #[test]
    fn iceman_chat_replays_reasoning_beside_tool_calls() {
        let mut tool_turn = LlmMessage::parts(
            Role::Assistant,
            vec![ContentPart::Thinking("check tool".into())],
        );
        tool_turn.tool_calls = vec![ToolCall::new(
            "call_1",
            "lookup",
            json!({ "query": "status" }),
        )];
        let req = LlmRequest::new(ICEMAN_MODEL, "").with_messages(vec![
            LlmMessage::user("Start."),
            LlmMessage::parts(
                Role::Assistant,
                vec![
                    ContentPart::Thinking("plan".into()),
                    ContentPart::Text("Hello".into()),
                ],
            ),
            tool_turn,
            LlmMessage::tool_result("call_1", r#"{"ok":true}"#),
        ]);

        let body = chat(&req).body;
        let messages = body["messages"].as_array().expect("messages array");
        assert_eq!(messages.len(), 4, "{messages:?}");
        assert_eq!(messages[0], json!({ "role": "user", "content": "Start." }));
        assert_eq!(
            messages[1],
            json!({ "role": "assistant", "content": "Hello", "reasoning_content": "plan" })
        );
        assert_eq!(
            messages[2],
            json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "lookup", "arguments": "{\"query\":\"status\"}" },
                }],
                "reasoning_content": "check tool",
            })
        );
        assert_eq!(
            messages[3],
            json!({ "role": "tool", "tool_call_id": "call_1", "content": "{\"ok\":true}" })
        );
    }

    // =======================================================================
    // Recorded SSE frames (verbatim except the marked completion)
    // =======================================================================

    /// `openai-responses-gpt-5-5-tool-loop.json`, interaction 1: the
    /// `function_call` lifecycle. Copied from the cassette's response body;
    /// event names and every data field (sequence_number, item ids, obfuscation
    /// strings, argument fragments) are as recorded.
    const RECORDED_FUNCTION_CALL_FRAMES: &str = r##"event: response.output_item.added
data: {"type":"response.output_item.added","sequence_number":83,"output_index":1,"item":{"type":"function_call","id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","call_id":"call_6cb82091500d42829687ed0f57f54610","name":"get_weather","arguments":"","status":"in_progress"}}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","sequence_number":84,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"delta":"{\"","obfuscation":"qJRMwccKV5kPh7"}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","sequence_number":85,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"delta":"city","obfuscation":"Nj0fguGokFlx"}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","sequence_number":86,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"delta":"\":\"","obfuscation":"l3fIup4KzZeAF"}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","sequence_number":87,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"delta":"Paris","obfuscation":"HpMzTIuADsg"}

event: response.function_call_arguments.delta
data: {"type":"response.function_call_arguments.delta","sequence_number":88,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"delta":"\"}","obfuscation":"JG1JDVCNCygIA8"}

event: response.function_call_arguments.done
data: {"type":"response.function_call_arguments.done","sequence_number":89,"item_id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","output_index":1,"arguments":"{\"city\":\"Paris\"}"}

event: response.output_item.done
data: {"type":"response.output_item.done","sequence_number":90,"output_index":1,"item":{"type":"function_call","id":"fc_00204eb62aefac52016b175042f92c87d1bc40c40c9f11e7aa","call_id":"call_6cb82091500d42829687ed0f57f54610","name":"get_weather","arguments":"{\"city\":\"Paris\"}","status":"completed"}}

"##;

    /// Trimmed from the cassette's `response.completed` frame: `type`,
    /// `sequence_number`, `response.id`, `response.status`, `response.output`
    /// (empty here) and `response.usage` are verbatim; encrypted reasoning,
    /// tool_usage and model metadata were removed.
    const RECORDED_COMPLETION_FRAME_TRIMMED: &str = r##"event: response.completed
data: {"type":"response.completed","sequence_number":91,"response":{"id":"resp_00204eb62aefac52016b17504048f887d196cc325a619f52ca","status":"completed","output":[],"usage":{"input_tokens":74,"output_tokens":49,"total_tokens":123}}}

"##;
}
