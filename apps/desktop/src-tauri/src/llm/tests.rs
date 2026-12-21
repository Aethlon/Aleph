//! Cross-module tests for the LLM layer.
//!
//! Fixtures are trimmed-but-realistic captures of each vendor's response
//! shape. Nothing here opens a socket: request building, response parsing and
//! stream folding are all pure functions over `serde_json` by design, which is
//! the reason this module can have tests at all (the old `swarm/llm.rs` had
//! none for its pricing or routing because both were hardcoded).

use super::*;
use futures::StreamExt;
use serde_json::json;

const KEY: &str = "sk-ant-0123456789abcdefSECRETVALUE";

fn cfg_for(id: &str) -> ProviderConfig {
    resolve_provider(id)
        .map(|p| ProviderConfig::new(p.id).with_auth(p.auth))
        .unwrap_or_else(|| ProviderConfig::new(id))
        .with_key(Some(KEY.to_string()))
}

fn header<'a>(p: &'a PreparedRequest, name: &str) -> Option<&'a str> {
    p.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn feed(d: &dyn Dialect, frames: &[&str]) -> LlmResponse {
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    let payload = frames.join("");
    for ev in decoder.push(payload.as_bytes()) {
        let _ = d.apply_stream_event(&mut state, ev);
    }
    for ev in decoder.finish() {
        let _ = d.apply_stream_event(&mut state, ev);
    }
    state.into_response()
}

// ===========================================================================
// OpenAI-compatible
// ===========================================================================

#[test]
fn openai_request_shape() {
    let d = OpenAiDialect::new();
    let req = LlmRequest::new("gpt-4o", "hello")
        .with_system("be terse")
        .with_tools(vec![ToolSpec::new(
            "view_file",
            "read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )])
        .with_temperature(0.2);
    let p = d.build(&req, &cfg_for("openai")).unwrap();

    assert_eq!(p.url, "https://api.openai.com/v1/chat/completions");
    assert_eq!(p.method, Method::Post);
    assert_eq!(
        header(&p, "authorization"),
        Some("Bearer sk-ant-0123456789abcdefSECRETVALUE")
    );
    assert_eq!(header(&p, "content-type"), Some("application/json"));
    assert_eq!(p.body["model"], "gpt-4o");
    assert_eq!(p.body["stream"], false);
    // No requested cap: the provider's model default applies.
    assert!(p.body.get("max_tokens").is_none());
    assert!(p.body.get("max_completion_tokens").is_none());
    let capped = d
        .build(
            &LlmRequest::new("gpt-4o", "hello").with_max_output_tokens(8_192),
            &cfg_for("openai"),
        )
        .unwrap();
    // `max_tokens`, not `max_completion_tokens`, for a classic model.
    assert_eq!(capped.body["max_tokens"], 8_192);
    let temp = p.body["temperature"].as_f64().unwrap();
    assert!((temp - 0.2).abs() < 1e-6, "temperature was {temp}");

    let msgs = p.body["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "system");
    assert_eq!(msgs[0]["content"], "be terse");
    assert_eq!(msgs[1]["role"], "user");
    assert_eq!(msgs[1]["content"], "hello");

    // OpenAI tool shape.
    let tools = p.body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["function"]["name"], "view_file");
    assert_eq!(
        tools[0]["function"]["parameters"]["properties"]["path"]["type"],
        "string"
    );
    // `parameters` is OpenAI's key, never Anthropic's.
    assert!(tools[0]["function"].get("input_schema").is_none());
}

#[test]
fn openai_reasoning_models_use_the_modern_parameter_names() {
    let d = OpenAiDialect::new();
    let req = LlmRequest::new("gpt-5.6-sol", "hi")
        .with_temperature(0.7)
        .with_max_output_tokens(16_384)
        .with_thinking(ThinkingMode::On {
            budget_tokens: 16_384,
        });
    let p = d.build(&req, &cfg_for("openai")).unwrap();
    assert_eq!(
        p.body["max_completion_tokens"], 16_384,
        "gpt-5 rejects max_tokens: {}",
        p.body
    );
    assert!(
        p.body.get("max_tokens").is_none(),
        "gpt-5 rejects max_tokens: {}",
        p.body
    );
    assert!(
        p.body.get("temperature").is_none(),
        "reasoning models reject temperature: {}",
        p.body
    );
    assert_eq!(p.body["reasoning_effort"], "high");
}

#[test]
fn openai_streaming_asks_for_usage() {
    let d = OpenAiDialect::new();
    let req = LlmRequest::new("gpt-4o", "hi")
        .with_stream(true)
        .with_tools(vec![ToolSpec::no_args("list_dir", "list a directory")]);
    let p = d.build(&req, &cfg_for("openai")).unwrap();
    assert_eq!(p.body["stream"], true);
    assert_eq!(
        p.body["stream_options"]["include_usage"], true,
        "without this, streamed turns report zero tokens"
    );
    assert_eq!(p.body["parallel_tool_calls"], true);
}

#[test]
fn openai_azure_uses_api_key_header() {
    let d = OpenAiDialect::new();
    let p = d
        .build(
            &LlmRequest::new("gpt-4.1", "hi"),
            &cfg_for("azure-openai")
                .with_base_url("https://res.openai.azure.com/openai?api-version=preview"),
        )
        .unwrap();
    assert_eq!(header(&p, "api-key"), Some(KEY));
    assert!(header(&p, "authorization").is_none());
    // The query string must survive path appending.
    assert_eq!(
        p.url,
        "https://res.openai.azure.com/openai/chat/completions?api-version=preview"
    );
}

#[test]
fn openai_parses_a_realistic_response() {
    let body = json!({
        "id": "chatcmpl-abc",
        "model": "gpt-5.6-sol",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "I'll read the file.",
                "reasoning_content": "The user wants the contents of main.rs.",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "view_file", "arguments": "{\"path\":\"src/main.rs\"}" }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {
            "prompt_tokens": 1820,
            "completion_tokens": 96,
            "total_tokens": 1916,
            "prompt_tokens_details": { "cached_tokens": 1536 },
            "completion_tokens_details": { "reasoning_tokens": 64 }
        }
    });
    let r = OpenAiDialect::new().parse(&body).unwrap();
    assert_eq!(r.text, "I'll read the file.");
    assert_eq!(
        r.reasoning.as_deref(),
        Some("The user wants the contents of main.rs.")
    );
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].id, "call_1");
    assert_eq!(r.tool_calls[0].name, "view_file");
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "src/main.rs"}));
    assert_eq!(r.usage.input_tokens, 1820);
    assert_eq!(r.usage.output_tokens, 96);
    // This is the number the old UsagePayload could not express.
    assert_eq!(r.usage.cached_input_tokens, 1536);
    assert_eq!(r.usage.reasoning_tokens, 64);
    assert_eq!(r.usage.total_tokens(), 1980);
    assert!(r.wants_tool_calls());
}

#[test]
fn openai_stream_reassembles_parallel_tool_fragments() {
    let d = OpenAiDialect::new();
    let frames = [
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"They want main.rs\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Reading \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"both files.\"}}]}\n\n",
        // Two calls in flight; fragments interleave and are keyed by index.
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"arguments\":\"\\\"b.ts\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"a.rs\\\"}\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":40,\"total_tokens\":140,\"prompt_tokens_details\":{\"cached_tokens\":80}}}\n\n",
        "data: [DONE]\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "Reading both files.");
    assert_eq!(r.reasoning.as_deref(), Some("They want main.rs"));
    assert_eq!(r.tool_calls.len(), 2, "parallel calls must both survive");
    assert_eq!(r.tool_calls[0].id, "call_a");
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "a.rs"}));
    assert_eq!(r.tool_calls[1].id, "call_b");
    assert_eq!(r.tool_calls[1].arguments, json!({"path": "b.ts"}));
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(r.usage.cached_input_tokens, 80);
}

#[test]
fn openai_stream_emits_typed_events() {
    let d = OpenAiDialect::new();
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    for ev in decoder.push(
        b"data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"why\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
    ) {
        d.apply_stream_event(&mut state, ev).unwrap();
    }
    let events = state.take_pending_events();
    assert_eq!(
        events,
        vec![
            LlmEvent::ReasoningDelta("why".into()),
            LlmEvent::TextDelta("ok".into()),
        ]
    );
}

#[test]
fn openai_non_stream_reads_reasoning_details_verbatim() {
    let body = json!({
        "choices": [{
            "message": {
                "content": "",
                "reasoning_details": [
                    { "type": "reasoning.encrypted", "data": "opaque", "vendor": { "nested": [1, 2] } }
                ]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
    });
    let r = OpenAiDialect::new().parse(&body).unwrap();
    assert_eq!(
        r.reasoning_details,
        Some(json!([
            { "type": "reasoning.encrypted", "data": "opaque", "vendor": { "nested": [1, 2] } }
        ])),
        "provider-owned fields must survive untouched"
    );
    assert_eq!(r.reasoning, None, "details are not scalar reasoning text");
}

#[test]
fn openai_stream_accumulates_reasoning_details_exactly() {
    let d = OpenAiDialect::new();
    let frames = [
        "data: {\"choices\":[{\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"Hel\",\"index\":0}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_details\":[{\"type\":\"reasoning.text\",\"text\":\"lo\",\"signature\":\"sig-1\"}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(
        r.reasoning_details,
        Some(json!([{
            "type": "reasoning.text",
            "text": "Hello",
            "index": 0,
            "signature": "sig-1"
        }])),
        "fragments merge, a late signature is kept"
    );
    assert_eq!(r.reasoning, None, "details must not become scalar text");
}

// ===========================================================================
// OpenAI Responses
// ===========================================================================

fn responses_cfg() -> ProviderConfig {
    cfg_for("opencode-go").with_base_url("https://opencode.ai/inference/go/openai/v1")
}

#[test]
fn responses_without_output_cap_defers_to_the_provider() {
    // Sub-agent turns pass `max_tokens: None`; the provider's own cap applies
    // instead of a small fallback that truncates long reasoning turns.
    let d = ResponsesDialect::new();
    let p = d
        .build(
            &LlmRequest::new("subq-savant-1.4-free", "hello"),
            &responses_cfg(),
        )
        .unwrap();
    assert!(
        p.body.get("max_output_tokens").is_none(),
        "uncapped response must not send a fallback cap: {}",
        p.body
    );
}

#[test]
fn responses_request_shape() {
    let d = ResponsesDialect::new();
    let req = LlmRequest::new("subq-savant-1.4-free", "hello")
        .with_system("be terse")
        .with_tools(vec![ToolSpec::new(
            "view_file",
            "read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )])
        .with_max_output_tokens(1024)
        .with_temperature(0.2);
    let p = d.build(&req, &responses_cfg()).unwrap();

    assert_eq!(
        p.url,
        "https://opencode.ai/inference/go/openai/v1/responses"
    );
    assert_eq!(p.method, Method::Post);
    assert_eq!(
        header(&p, "authorization"),
        Some("Bearer sk-ant-0123456789abcdefSECRETVALUE")
    );
    assert_eq!(p.body["model"], "subq-savant-1.4-free");
    assert_eq!(p.body["instructions"], "be terse");
    assert_eq!(p.body["stream"], false);
    assert_eq!(p.body["store"], false, "agent turns must not be stored");
    assert_eq!(p.body["max_output_tokens"], 1024);
    assert!(
        p.body.get("messages").is_none(),
        "Responses uses `input`, not `messages`: {}",
        p.body
    );
    assert_eq!(
        p.body["input"],
        json!([{ "role": "user", "content": [{ "type": "input_text", "text": "hello" }] }])
    );
    assert_eq!(
        p.body["input"][0]["content"][0]["type"], "input_text",
        "user text is input_text in Responses"
    );

    // Flat function tools, not the nested Chat Completions shape.
    let tools = p.body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["name"], "view_file");
    assert_eq!(
        tools[0]["parameters"]["properties"]["path"]["type"],
        "string"
    );
    assert!(tools[0].get("function").is_none());
    assert_eq!(p.body["tool_choice"], "auto");
    let temp = p.body["temperature"].as_f64().unwrap();
    assert!((temp - 0.2).abs() < 1e-6, "temperature was {temp}");
}

#[test]
fn responses_request_body_is_golden() {
    let d = ResponsesDialect::new();
    let req = LlmRequest::new("subq-savant-1.4-free", "hello")
        .with_system("be terse")
        .with_max_output_tokens(16)
        .with_stream(true)
        .with_tools(vec![ToolSpec::no_args("world_status", "world")]);
    let p = d.build(&req, &responses_cfg()).unwrap();
    assert_eq!(
        p.body,
        json!({
            "model": "subq-savant-1.4-free",
            "stream": true,
            "store": false,
            "instructions": "be terse",
            "input": [{
                "role": "user",
                "content": [{ "type": "input_text", "text": "hello" }]
            }],
            "max_output_tokens": 16,
            "tools": [{
                "type": "function",
                "name": "world_status",
                "description": "world",
                "parameters": { "type": "object", "properties": {}, "required": [] }
            }],
            "tool_choice": "auto",
            "parallel_tool_calls": true
        })
    );
}

#[test]
fn dialect_ids_map_from_catalog_routes() {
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
    assert_eq!(DialectId::from_route("interactions"), None);
    assert_eq!(DialectId::from_route("generate-content"), None);
}

#[test]
fn responses_request_maps_tool_round_trip_and_images() {
    let d = ResponsesDialect::new();
    let req = LlmRequest::new("subq-savant-1.4-free", "").with_messages(vec![
        LlmMessage::user("look"),
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Text("reading".into()),
            tool_calls: vec![ToolCall::new(
                "call_a",
                "view_file",
                json!({"path": "a.rs"}),
            )],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::tool_result("call_a", "fn main() {}"),
        LlmMessage::parts(
            Role::User,
            vec![
                ContentPart::Text("and this".into()),
                ContentPart::Image {
                    media_type: "image/png".into(),
                    data: "AAAA".into(),
                    source: ImageSource::Base64,
                },
            ],
        ),
    ]);
    let p = d.build(&req, &responses_cfg()).unwrap();
    let input = p.body["input"].as_array().unwrap();

    assert_eq!(
        input[0],
        json!({ "role": "user", "content": [{ "type": "input_text", "text": "look" }] })
    );
    assert_eq!(input[1]["role"], "assistant");
    assert_eq!(input[1]["content"][0]["type"], "output_text");
    assert_eq!(
        input[2],
        json!({
            "type": "function_call",
            "call_id": "call_a",
            "name": "view_file",
            "arguments": "{\"path\":\"a.rs\"}"
        })
    );
    assert_eq!(
        input[3],
        json!({
            "type": "function_call_output",
            "call_id": "call_a",
            "output": "fn main() {}"
        })
    );
    assert_eq!(input[4]["role"], "user");
    assert_eq!(
        input[4]["content"][0],
        json!({ "type": "input_text", "text": "and this" })
    );
    assert_eq!(
        input[4]["content"][1],
        json!({ "type": "input_image", "image_url": "data:image/png;base64,AAAA" })
    );
}

#[test]
fn responses_reasoning_effort_moves_under_reasoning() {
    let d = ResponsesDialect::new();
    let req = LlmRequest::new("subq-savant-1.4-free", "hi")
        .with_extra(json!({ "reasoning_effort": "high" }));
    let p = d.build(&req, &responses_cfg()).unwrap();
    assert_eq!(p.body["reasoning"]["effort"], "high");
    assert!(
        p.body.get("reasoning_effort").is_none(),
        "the Chat Completions key must not also be sent: {}",
        p.body
    );
}

#[test]
fn responses_stream_folds_text_reasoning_and_usage() {
    let d = ResponsesDialect::new();
    let frames = [
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"subq-savant-1.4-free\",\"status\":\"in_progress\"}}\n\n",
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n",
        "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"They want the file.\"}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Reading \"}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"it.\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":120,\"output_tokens\":8,\"total_tokens\":128,\"input_tokens_details\":{\"cached_tokens\":100},\"output_tokens_details\":{\"reasoning_tokens\":5}}}}\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "Reading it.");
    assert_eq!(r.reasoning.as_deref(), Some("They want the file."));
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.usage.input_tokens, 120);
    assert_eq!(r.usage.output_tokens, 8);
    assert_eq!(r.usage.cached_input_tokens, 100);
    assert_eq!(r.usage.reasoning_tokens, 5);
}

#[test]
fn responses_stream_reassembles_function_call_fragments_once() {
    let d = ResponsesDialect::new();
    let frames = [
        "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"status\":\"in_progress\",\"call_id\":\"call_a\",\"name\":\"view_file\",\"arguments\":\"\"}}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"{\\\"path\\\":\"}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"output_index\":0,\"delta\":\"\\\"a.rs\\\"}\"}\n\n",
        "event: response.function_call_arguments.done\ndata: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"fc_1\",\"output_index\":0,\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}\n\n",
        "event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"status\":\"completed\",\"call_id\":\"call_a\",\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_a\",\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}],\"usage\":{\"input_tokens\":30,\"output_tokens\":6,\"total_tokens\":36}}}\n\n",
    ];
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    let mut events = Vec::new();
    for frame in frames {
        for ev in decoder.push(frame.as_bytes()) {
            d.apply_stream_event(&mut state, ev).unwrap();
            events.extend(state.take_pending_events());
        }
    }
    for ev in decoder.finish() {
        d.apply_stream_event(&mut state, ev).unwrap();
    }
    events.extend(state.take_pending_events());

    let ready: Vec<ToolCall> = events
        .iter()
        .filter_map(|ev| match ev {
            LlmEvent::ToolCallReady(call) => Some(call.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        ready.len(),
        1,
        "done + output_item.done must not duplicate: {ready:?}"
    );
    assert_eq!(ready[0].id, "call_a");
    assert_eq!(ready[0].arguments, json!({"path": "a.rs"}));

    let r = state.into_response();
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(r.tool_calls, ready);
    assert_eq!(r.usage.input_tokens, 30);
}

#[test]
fn responses_non_streaming_parses_message_call_and_reasoning() {
    let d = ResponsesDialect::new();
    let body = json!({
        "id": "resp_1",
        "status": "completed",
        "output": [
            {
                "type": "reasoning",
                "id": "rs_1",
                "summary": [{ "type": "summary_text", "text": "Two files." }]
            },
            {
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "Reading them." }]
            },
            {
                "type": "function_call",
                "call_id": "call_a",
                "name": "view_file",
                "arguments": "{\"path\":\"a.rs\"}"
            }
        ],
        "usage": {
            "input_tokens": 220,
            "output_tokens": 42,
            "input_tokens_details": { "cached_tokens": 200 },
            "output_tokens_details": { "reasoning_tokens": 12 }
        }
    });
    let r = d.parse(&body).unwrap();
    assert_eq!(r.text, "Reading them.");
    assert_eq!(r.reasoning.as_deref(), Some("Two files."));
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].id, "call_a");
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "a.rs"}));
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(r.usage.cached_input_tokens, 200);
    assert_eq!(r.usage.reasoning_tokens, 12);
}

#[test]
fn responses_incomplete_max_output_tokens_is_length() {
    let d = ResponsesDialect::new();
    let body = json!({
        "status": "incomplete",
        "incomplete_details": { "reason": "max_output_tokens" },
        "output": [{ "type": "message", "content": [{ "type": "output_text", "text": "partial" }] }]
    });
    let r = d.parse(&body).unwrap();
    assert_eq!(r.finish_reason, FinishReason::Length);
}

#[test]
fn responses_stream_failure_is_typed_and_redacted() {
    let d = ResponsesDialect::new();
    let secret = "sk-ant-0123456789abcdefSECRETVALUE";
    let frame = format!(
        "event: response.failed\ndata: {{\"type\":\"response.failed\",\"response\":{{\"id\":\"resp_1\",\"status\":\"failed\",\"error\":{{\"code\":\"server_error\",\"message\":\"upstream rejected key {secret} while reading\"}}}}}}\n\n"
    );
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    let mut err = None;
    let mut events = Vec::new();
    for ev in decoder.push(frame.as_bytes()) {
        if let Err(e) = d.apply_stream_event(&mut state, ev) {
            err = Some(e.to_string());
        }
        events.extend(state.take_pending_events());
    }

    let err = err.expect("a failed response is an error");
    assert!(
        !err.contains(secret),
        "the key leaked into the error: {err}"
    );
    assert!(err.contains("upstream rejected"), "{err}");
    let error_event = events
        .iter()
        .find_map(|ev| match ev {
            LlmEvent::Error(msg) => Some(msg.clone()),
            _ => None,
        })
        .expect("the consumer still sees an error event");
    assert!(
        !error_event.contains(secret),
        "the key leaked into the event: {error_event}"
    );
    assert_eq!(state.into_response().finish_reason, FinishReason::Error);
}

#[test]
fn responses_url_maps_the_openai_base_and_keeps_query() {
    let d = ResponsesDialect::new();
    for (base, expected) in [
        (
            "https://opencode.ai/inference/go/openai/v1",
            "https://opencode.ai/inference/go/openai/v1/responses",
        ),
        (
            "https://opencode.ai/inference/go/openai/v1/chat/completions",
            "https://opencode.ai/inference/go/openai/v1/responses",
        ),
        (
            "https://opencode.ai/inference/go/openai/v1/responses",
            "https://opencode.ai/inference/go/openai/v1/responses",
        ),
        (
            "https://proxy.test/openai?api-version=preview",
            "https://proxy.test/openai/responses?api-version=preview",
        ),
    ] {
        let p = d
            .build(
                &LlmRequest::new("m", "hi"),
                &ProviderConfig::new("opencode-go")
                    .with_auth(AuthStyle::Bearer)
                    .with_base_url(base),
            )
            .unwrap();
        assert_eq!(p.url, expected, "base {base}");
    }
}

// ===========================================================================
// Anthropic
// ===========================================================================

#[test]
fn anthropic_request_shape() {
    let d = AnthropicDialect::new();
    let req = LlmRequest::new("claude-sonnet-5", "hello")
        .with_system("be terse")
        .with_tools(vec![ToolSpec::new(
            "view_file",
            "read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )]);
    let p = d.build(&req, &cfg_for("anthropic")).unwrap();

    assert_eq!(p.url, "https://api.anthropic.com/v1/messages");
    assert_eq!(header(&p, "x-api-key"), Some(KEY));
    assert_eq!(header(&p, "anthropic-version"), Some("2023-06-01"));
    assert!(header(&p, "authorization").is_none());
    assert_eq!(p.body["model"], "claude-sonnet-5");
    assert_eq!(p.body["system"], "be terse");
    // `max_tokens` is mandatory on this API.
    assert_eq!(p.body["max_tokens"], 64_000);

    // Anthropic tool shape.
    let tools = p.body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["name"], "view_file");
    assert_eq!(
        tools[0]["input_schema"]["properties"]["path"]["type"], "string",
        "Anthropic uses input_schema, not parameters"
    );
    assert!(tools[0].get("function").is_none());

    // System text must not also appear as a message.
    let msgs = p.body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[0]["content"][0]["type"], "text");
}

#[test]
fn anthropic_version_prefixed_base_does_not_double_v1() {
    let d = AnthropicDialect::new();
    let p = d
        .build(
            &LlmRequest::new("m", "hi"),
            &cfg_for("anthropic").with_base_url("https://opencode.ai/inference/go/anthropic/v1"),
        )
        .unwrap();
    assert_eq!(
        p.url,
        "https://opencode.ai/inference/go/anthropic/v1/messages"
    );
}

#[test]
fn anthropic_thinking_clamps_the_budget_and_drops_temperature() {
    let d = AnthropicDialect::new();
    let req = LlmRequest::new("claude-sonnet-5", "hi")
        .with_max_output_tokens(4_096)
        .with_temperature(0.3)
        .with_thinking(ThinkingMode::On {
            budget_tokens: 100_000,
        });
    let p = d.build(&req, &cfg_for("anthropic")).unwrap();
    let budget = p.body["thinking"]["budget_tokens"].as_u64().unwrap();
    assert!(
        budget < 4_096,
        "budget {budget} would leave no room for output"
    );
    assert!(
        p.body.get("temperature").is_none(),
        "extended thinking + temperature is a hard 400: {}",
        p.body
    );
}

#[test]
fn anthropic_merges_consecutive_tool_results() {
    let d = AnthropicDialect::new();
    let req = LlmRequest::new("claude-sonnet-5", "continue").with_messages(vec![
        LlmMessage::user("fix it"),
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![ContentPart::Text("checking".into())]),
            tool_calls: vec![
                ToolCall::new("toolu_1", "view_file", json!({"path": "a.rs"})),
                ToolCall::new("toolu_2", "view_file", json!({"path": "b.rs"})),
            ],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::tool_result("toolu_1", "contents of a"),
        LlmMessage::tool_result("toolu_2", "contents of b"),
    ]);
    let p = d.build(&req, &cfg_for("anthropic")).unwrap();
    let msgs = p.body["messages"].as_array().unwrap();

    assert_eq!(msgs.len(), 3, "two tool results must share one user turn");
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(msgs[1]["content"].as_array().unwrap().len(), 3);
    assert_eq!(msgs[2]["role"], "user");
    let results = msgs[2]["content"].as_array().unwrap();
    assert_eq!(results[0]["type"], "tool_result");
    assert_eq!(results[0]["tool_use_id"], "toolu_1");
    assert_eq!(results[0]["content"], "contents of a");
    assert_eq!(results[1]["tool_use_id"], "toolu_2");

    let roles = msgs
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect::<Vec<_>>();
    let mut sorted = roles.clone();
    sorted.dedup();
    assert_eq!(roles.len(), sorted.len(), "roles must alternate: {roles:?}");
}

#[test]
fn anthropic_parses_a_realistic_response() {
    let body = json!({
        "id": "msg_01",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-5",
        "content": [
            { "type": "thinking", "thinking": "Two files to read." },
            { "type": "text", "text": "Reading them." },
            { "type": "tool_use", "id": "toolu_1", "name": "view_file", "input": { "path": "a.rs" } },
            { "type": "tool_use", "id": "toolu_2", "name": "view_file", "input": { "path": "b.rs" } }
        ],
        "stop_reason": "tool_use",
        "usage": {
            "input_tokens": 12_000,
            "output_tokens": 340,
            "cache_read_input_tokens": 9_600,
            "cache_creation_input_tokens": 800
        }
    });
    let r = AnthropicDialect::new().parse(&body).unwrap();
    assert_eq!(r.text, "Reading them.");
    assert_eq!(r.reasoning.as_deref(), Some("Two files to read."));
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(
        r.tool_calls.len(),
        2,
        "the old parser dropped the second tool_use"
    );
    assert_eq!(r.tool_calls[0].id, "toolu_1");
    assert_eq!(r.tool_calls[1].arguments, json!({"path": "b.rs"}));
    assert_eq!(r.usage.input_tokens, 12_000);
    assert_eq!(r.usage.output_tokens, 340);
    assert_eq!(r.usage.cached_input_tokens, 9_600);
}

#[test]
fn anthropic_stream_handles_parallel_tool_calls() {
    let d = AnthropicDialect::new();
    let frames = [
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":500,\"cache_read_input_tokens\":400,\"output_tokens\":0}}}\n\n",
        // Block 0: thinking (first fragment rides in content_block_start).
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"Need both\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\" files\"}}\n\n",
        // Block 1: text.
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"On it. \"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Reading both.\"}}\n\n",
        // Block 2: first tool call.
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"view_file\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"a.rs\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        // Block 3: second tool call - the case the old accumulator lost.
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_2\",\"name\":\"view_file\",\"input\":{}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"b.rs\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":3,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        // message_delta carries only output_tokens; input must not be zeroed.
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":210}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "On it. Reading both.");
    assert_eq!(r.reasoning.as_deref(), Some("Need both files"));
    assert_eq!(
        r.tool_calls.len(),
        2,
        "parallel Anthropic tool calls must survive"
    );
    assert_eq!(r.tool_calls[0].id, "toolu_1");
    assert_eq!(r.tool_calls[0].name, "view_file");
    assert_eq!(r.tool_calls[0].arguments, json!({"path": "a.rs"}));
    assert_eq!(r.tool_calls[1].id, "toolu_2");
    assert_eq!(r.tool_calls[1].arguments, json!({"path": "b.rs"}));
    assert_eq!(r.finish_reason, FinishReason::ToolUse);
    assert_eq!(
        r.usage.input_tokens, 500,
        "message_delta must not zero input_tokens"
    );
    assert_eq!(r.usage.output_tokens, 210);
    assert_eq!(r.usage.cached_input_tokens, 400);
}

#[test]
fn anthropic_stream_captures_the_model_id() {
    let d = AnthropicDialect::new();
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    for ev in decoder.push(
        b"data: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5\",\"usage\":{\"input_tokens\":5}}}\n\n",
    ) {
        d.apply_stream_event(&mut state, ev).unwrap();
    }
    assert_eq!(state.model.as_deref(), Some("claude-sonnet-5"));
}

#[test]
fn anthropic_surfaces_in_band_stream_errors() {
    let d = AnthropicDialect::new();
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    let mut err = None;
    for ev in decoder.push(
        b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
    ) {
        err = d.apply_stream_event(&mut state, ev).err();
    }
    assert!(err.is_some());
    assert_eq!(state.finish_reason_or_default(), FinishReason::Error);
    let events = state.take_pending_events();
    assert!(matches!(events.first(), Some(LlmEvent::Error(_))));
}

#[test]
fn anthropic_ping_and_signature_deltas_are_ignored() {
    let d = AnthropicDialect::new();
    let r = feed(
        &d,
        &[
            "event: ping\ndata: {\"type\":\"ping\"}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hi\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"abc\"}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ],
    );
    assert_eq!(r.text, "hi");
    assert_eq!(r.finish_reason, FinishReason::Stop);
}

// ===========================================================================
// Gemini
// ===========================================================================

#[test]
fn gemini_request_shape() {
    let d = GeminiDialect::new();
    let req = LlmRequest::new("gemini-3.5-pro", "hello")
        .with_system("be terse")
        .with_max_output_tokens(8_192)
        .with_tools(vec![ToolSpec::new(
            "view_file",
            "read a file",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        )]);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();

    assert_eq!(
        p.url,
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-3.5-pro:generateContent"
    );
    assert_eq!(header(&p, "x-goog-api-key"), Some(KEY));
    assert_eq!(p.body["systemInstruction"]["parts"][0]["text"], "be terse");
    assert_eq!(p.body["generationConfig"]["maxOutputTokens"], 8_192);
    assert_eq!(p.body["contents"][0]["role"], "user");

    // Gemini tool shape.
    let tools = p.body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["functionDeclarations"][0]["name"], "view_file");
    assert_eq!(
        tools[0]["functionDeclarations"][0]["parameters"]["properties"]["path"]["type"],
        "string"
    );
}

#[test]
fn gemini_streaming_uses_stream_generate_content() {
    let d = GeminiDialect::new();
    let req = LlmRequest::new("gemini-3.5-pro", "hi").with_stream(true);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    assert!(p.url.contains(":streamGenerateContent"), "{}", p.url);
    assert!(p.url.contains("alt=sse"), "{}", p.url);
    // ...but the harness does not stream Gemini (see the dialect docs).
    assert!(!d.supports_streaming());
}

#[test]
fn gemini_thinking_config_depends_on_the_generation() {
    let d = GeminiDialect::new();
    let req = LlmRequest::new("gemini-3.5-pro", "hi").with_thinking(ThinkingMode::On {
        budget_tokens: 20_000,
    });
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    assert_eq!(
        p.body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "high"
    );

    let req = LlmRequest::new("gemini-2.5-pro", "hi").with_thinking(ThinkingMode::Off);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    assert_eq!(
        p.body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        0
    );
}

#[test]
fn gemini_parses_a_realistic_response() {
    let body = json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [
                    { "text": "Let me check.", "thought": true },
                    { "text": "Searching." },
                    { "functionCall": { "name": "grep_search", "args": { "pattern": "TODO" } } }
                ]
            },
            "finishReason": "STOP"
        }],
        "usageMetadata": {
            "promptTokenCount": 9_000,
            "candidatesTokenCount": 120,
            "totalTokenCount": 9_400,
            "cachedContentTokenCount": 7_000,
            "thoughtsTokenCount": 40
        }
    });
    let r = GeminiDialect::new().parse(&body).unwrap();
    assert_eq!(r.text, "Searching.");
    assert_eq!(r.reasoning.as_deref(), Some("Let me check."));
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].name, "grep_search");
    assert_eq!(r.tool_calls[0].arguments, json!({"pattern": "TODO"}));
    assert_eq!(r.usage.input_tokens, 9_000);
    assert_eq!(r.usage.cached_input_tokens, 7_000);
    assert_eq!(r.usage.reasoning_tokens, 40);
}

#[test]
fn gemini_safety_finish_reason_maps_to_content_filter() {
    let body = json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": "" }] },
            "finishReason": "SAFETY"
        }]
    });
    let r = GeminiDialect::new().parse(&body).unwrap();
    assert_eq!(r.finish_reason, FinishReason::ContentFilter);
}

#[test]
fn gemini_blocked_prompt_is_an_error() {
    let body = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
    let err = GeminiDialect::new().parse(&body).unwrap_err();
    assert!(matches!(err, LlmError::ContentFiltered(_)));
}

#[test]
fn gemini_stream_appends_chunks() {
    let d = GeminiDialect::new();
    let frames = [
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hel\"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"lo\"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"list_dir\",\"args\":{}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":10,\"candidatesTokenCount\":5}}\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "Hello");
    assert_eq!(r.tool_calls.len(), 1);
    assert_eq!(r.tool_calls[0].name, "list_dir");
    assert_eq!(r.finish_reason, FinishReason::Stop);
    assert_eq!(r.usage.input_tokens, 10);
    assert_eq!(r.usage.output_tokens, 5);
}

/// Gemini never returns tool-call ids, so a parsed id has to map back to the
/// function name or the next request cannot be built.
#[test]
fn gemini_tool_round_trip_recovers_function_names() {
    let d = GeminiDialect::new();
    let parsed = d
        .parse(&json!({
            "candidates": [{
                "content": { "parts": [
                    { "functionCall": { "name": "view_file", "args": { "path": "a.rs" } } }
                ]},
                "finishReason": "STOP"
            }]
        }))
        .unwrap();
    let call = parsed.tool_calls[0].clone();

    let req = LlmRequest::new("gemini-3.5-pro", "continue").with_messages(vec![
        LlmMessage::user("fix it"),
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![]),
            tool_calls: vec![call],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::tool_result("call_0", "contents of a.rs"),
    ]);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    let contents = p.body["contents"].as_array().unwrap();
    let fr = &contents[2]["parts"][0]["functionResponse"];
    assert_eq!(fr["name"], "view_file", "name must survive the round trip");
    assert_eq!(fr["response"]["result"], "contents of a.rs");
}

// ===========================================================================
// Local
// ===========================================================================

#[test]
fn local_request_has_no_auth_and_no_stream_options() {
    let d = LocalDialect::new();
    let req = LlmRequest::new("qwen3-coder:30b", "hi")
        .with_stream(true)
        .with_tools(vec![ToolSpec::no_args("list_dir", "list a directory")]);
    let p = d
        .build(
            &req,
            &ProviderConfig::new("ollama").with_key(Some("ignored".into())),
        )
        .unwrap();
    assert_eq!(p.url, "http://localhost:11434/v1/chat/completions");
    assert!(
        p.headers.iter().all(|(k, _)| !is_secret_header(k)),
        "a local server must not receive a credential: {:?}",
        p.headers
    );
    assert!(p.body.get("stream_options").is_none());
    assert_eq!(p.body["stream"], true);
    assert_eq!(p.body["tools"][0]["function"]["name"], "list_dir");
}

#[test]
fn local_parses_the_ollama_native_shape() {
    let r = LocalDialect::new()
        .parse(&json!({
            "model": "qwen3-coder:30b",
            "message": { "role": "assistant", "content": "Hello there" },
            "done": true,
            "prompt_eval_count": 220,
            "eval_count": 31
        }))
        .unwrap();
    assert_eq!(r.text, "Hello there");
    assert_eq!(r.usage.input_tokens, 220);
    assert_eq!(r.usage.output_tokens, 31);
}

#[test]
fn local_stream_handles_bare_json_lines() {
    let d = LocalDialect::new();
    let frames = [
        "{\"model\":\"qwen3\",\"message\":{\"role\":\"assistant\",\"content\":\"Hello \"},\"prompt_eval_count\":10}\n",
        "{\"model\":\"qwen3\",\"message\":{\"role\":\"assistant\",\"content\":\"world\"}}\n",
        "{\"model\":\"qwen3\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"eval_count\":4}\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "Hello world");
    assert_eq!(r.usage.input_tokens, 10);
    assert_eq!(r.usage.output_tokens, 4);
}

#[test]
fn local_streams_openai_compat_sse_too() {
    let d = LocalDialect::new();
    let frames = [
        "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        "data: [DONE]\n\n",
    ];
    let r = feed(&d, &frames);
    assert_eq!(r.text, "hi");
    assert_eq!(r.finish_reason, FinishReason::Stop);
}

// ===========================================================================
// History normalization on the wire
// ===========================================================================

/// OpenAI's wire rule: a `tool` message only after the assistant turn that
/// declared its id, each id answered once, and no open round before another
/// turn or at the end of the request.
fn assert_openai_tool_pairing(messages: &[Value]) {
    let mut declared: Vec<String> = Vec::new();
    let mut answered: Vec<String> = Vec::new();
    for message in messages {
        match message["role"].as_str() {
            Some("assistant") => {
                assert_eq!(
                    declared.len(),
                    answered.len(),
                    "an assistant turn arrived with an unanswered call: {messages:#?}"
                );
                declared = message["tool_calls"]
                    .as_array()
                    .map(|calls| {
                        calls
                            .iter()
                            .map(|call| call["id"].as_str().expect("tool call id").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut unique = declared.clone();
                unique.sort();
                unique.dedup();
                assert_eq!(
                    declared.len(),
                    unique.len(),
                    "reused call id: {messages:#?}"
                );
                answered.clear();
            }
            Some("tool") => {
                let id = message["tool_call_id"].as_str().expect("tool_call_id");
                assert!(
                    declared.iter().any(|call| call == id),
                    "tool message for an undeclared call: {messages:#?}"
                );
                assert!(
                    !answered.iter().any(|call| call == id),
                    "call answered twice: {messages:#?}"
                );
                answered.push(id.to_string());
            }
            _ => assert_eq!(
                declared.len(),
                answered.len(),
                "open tool round before a non-tool message: {messages:#?}"
            ),
        }
    }
    assert_eq!(
        declared.len(),
        answered.len(),
        "open tool round at the end: {messages:#?}"
    );
}

#[test]
fn openai_wire_downgrades_an_orphan_tool_result() {
    let d = OpenAiDialect::new();
    let req = LlmRequest::new("gpt-4o", "").with_messages(vec![
        LlmMessage::assistant("the call was truncated"),
        LlmMessage::tool_result("ghost", "no such call"),
    ]);
    let p = d.build(&req, &cfg_for("openai")).unwrap();
    let messages = p.body["messages"].as_array().unwrap();
    assert!(
        messages.iter().all(|m| m["role"] != "tool"),
        "an orphan result must not be a tool message: {messages:#?}"
    );
    assert!(
        messages.iter().any(|m| m["content"]
            .as_str()
            .is_some_and(|c| c.contains("no such call") && c.contains("untrusted observation"))),
        "orphan body must survive as a labelled observation: {messages:#?}"
    );
    assert_openai_tool_pairing(messages);
}

#[test]
fn openai_wire_drops_an_unanswered_declaration() {
    let d = OpenAiDialect::new();
    let req = LlmRequest::new("gpt-4o", "").with_messages(vec![
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![]),
            tool_calls: vec![ToolCall::new("call_1", "run_command", json!({}))],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::user("never mind"),
    ]);
    let p = d.build(&req, &cfg_for("openai")).unwrap();
    let messages = p.body["messages"].as_array().unwrap();
    assert!(
        messages.iter().all(|m| m.get("tool_calls").is_none()),
        "a call no result can answer must not stay: {messages:#?}"
    );
    assert_openai_tool_pairing(messages);
}

#[test]
fn openai_wire_keeps_pairing_valid_when_an_id_is_reused() {
    let d = OpenAiDialect::new();
    let call = |name: &str| LlmMessage {
        role: Role::Assistant,
        content: MessageContent::Parts(vec![]),
        tool_calls: vec![ToolCall::new("call_1", name, json!({}))],
        tool_call_id: None,
        is_error: false,
    };
    let req = LlmRequest::new("gpt-4o", "").with_messages(vec![
        call("a"),
        LlmMessage::tool_result("call_1", "A"),
        call("b"),
        LlmMessage::tool_result("call_1", "B"),
        LlmMessage::user("next"),
    ]);
    let p = d.build(&req, &cfg_for("openai")).unwrap();
    assert_openai_tool_pairing(p.body["messages"].as_array().unwrap());
}

#[test]
fn anthropic_wire_fixture_pairs_calls_and_results() {
    let d = AnthropicDialect::new();
    let req = LlmRequest::new("claude-sonnet-5", "").with_messages(vec![
        LlmMessage::user("fix it"),
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![ContentPart::Text("checking".into())]),
            tool_calls: vec![
                ToolCall::new("toolu_1", "view_file", json!({"path": "a.rs"})),
                ToolCall::new("toolu_2", "view_file", json!({"path": "b.rs"})),
            ],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::tool_result("toolu_1", "a"),
        LlmMessage::tool_result("toolu_2", "b"),
        LlmMessage::user("continue"),
    ]);
    let p = d.build(&req, &cfg_for("anthropic")).unwrap();
    assert_eq!(
        p.body["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "fix it" }] },
            { "role": "assistant", "content": [
                { "type": "text", "text": "checking" },
                { "type": "tool_use", "id": "toolu_1", "name": "view_file", "input": { "path": "a.rs" } },
                { "type": "tool_use", "id": "toolu_2", "name": "view_file", "input": { "path": "b.rs" } },
            ]},
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "toolu_1", "content": "a" },
                { "type": "tool_result", "tool_use_id": "toolu_2", "content": "b" },
                { "type": "text", "text": "continue" },
            ]},
        ])
    );
}

#[test]
fn anthropic_wire_encodes_a_tool_result_part_once_with_the_wire_key() {
    let d = AnthropicDialect::new();
    let req = LlmRequest::new("claude-sonnet-5", "").with_messages(vec![
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![]),
            tool_calls: vec![ToolCall::new("toolu_1", "view_file", json!({}))],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage {
            role: Role::Tool,
            content: MessageContent::Parts(vec![ContentPart::ToolResult {
                tool_call_id: "toolu_1".into(),
                content: "contents".into(),
                is_error: false,
            }]),
            tool_calls: Vec::new(),
            tool_call_id: Some("toolu_1".into()),
            is_error: false,
        },
    ]);
    let p = d.build(&req, &cfg_for("anthropic")).unwrap();
    let content = p.body["messages"][1]["content"].as_array().unwrap();
    let results: Vec<&Value> = content
        .iter()
        .filter(|b| b["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 1, "one block per result: {content:?}");
    assert_eq!(results[0]["tool_use_id"], "toolu_1");
    assert!(
        results[0].get("tool_call_id").is_none(),
        "the contract key must not leak to the wire: {}",
        results[0]
    );
}

#[test]
fn responses_wire_never_emits_an_orphan_function_output() {
    let d = ResponsesDialect::new();
    let req = LlmRequest::new("subq-savant-1.4-free", "").with_messages(vec![
        LlmMessage::assistant("the call was truncated"),
        LlmMessage::tool_result("ghost", "no such call"),
    ]);
    let p = d.build(&req, &responses_cfg()).unwrap();
    let input = p.body["input"].as_array().unwrap();
    assert!(
        input
            .iter()
            .all(|item| item["type"] != "function_call_output"),
        "an output for an undeclared call is a hard 400: {input:#?}"
    );
}

#[test]
fn gemini_wire_keeps_an_orphan_result_as_text() {
    let d = GeminiDialect::new();
    let req = LlmRequest::new("gemini-3.5-pro", "").with_messages(vec![
        LlmMessage::assistant("the call was truncated"),
        LlmMessage::tool_result("ghost", "no such call"),
    ]);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    let contents = p.body["contents"].as_array().unwrap();
    assert!(
        contents
            .iter()
            .flat_map(|c| c["parts"].as_array().unwrap())
            .all(|part| part.get("functionResponse").is_none()),
        "a response with no call is invalid: {contents:#?}"
    );
    assert!(contents.iter().any(|c| c["parts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|part| part["text"]
            .as_str()
            .is_some_and(|t| t.contains("no such call") && t.contains("untrusted observation")))));
}

#[test]
fn gemini_wire_drops_an_unanswered_function_call() {
    let d = GeminiDialect::new();
    let req = LlmRequest::new("gemini-3.5-pro", "").with_messages(vec![
        LlmMessage {
            role: Role::Assistant,
            content: MessageContent::Parts(vec![]),
            tool_calls: vec![ToolCall::new("call_1", "run_command", json!({}))],
            tool_call_id: None,
            is_error: false,
        },
        LlmMessage::user("next"),
    ]);
    let p = d.build(&req, &cfg_for("gemini")).unwrap();
    let contents = p.body["contents"].as_array().unwrap();
    assert!(
        contents
            .iter()
            .flat_map(|c| c["parts"].as_array().unwrap())
            .all(|part| part.get("functionCall").is_none()),
        "a call with no response must not stay: {contents:#?}"
    );
}

// ===========================================================================
// SSE framing
// ===========================================================================

#[test]
fn sse_decoder_handles_awkward_framing() {
    let mut d = SseDecoder::new();
    let mut frames = d.push(b"event: a\r\ndata: {\"x\":1}\r\n\r\n: keepalive\r\n\r\ndata: line1\ndata: line2\n\ndata: [DONE]\n");
    frames.extend(d.finish());
    assert_eq!(frames.len(), 4);
    assert_eq!(
        frames[0],
        SseEvent::Event {
            event: Some("a".into()),
            data: "{\"x\":1}".into()
        }
    );
    assert_eq!(frames[1], SseEvent::Comment(" keepalive".into()));
    assert_eq!(
        frames[2],
        SseEvent::Event {
            event: None,
            data: "line1\nline2".into()
        }
    );
    assert!(frames[3].is_done());
}

#[test]
fn sse_decoder_buffers_partial_lines_across_chunks() {
    let mut d = SseDecoder::new();
    assert!(
        d.push(b"data: {\"a\":").is_empty(),
        "partial lines must not be emitted"
    );
    assert!(
        d.push(b"1}\n").is_empty(),
        "the frame needs its blank-line terminator"
    );
    assert_eq!(
        d.push(b"\n").as_slice(),
        &[SseEvent::Event {
            event: None,
            data: "{\"a\":1}".into()
        }]
    );
}

#[test]
fn sse_decoder_flushes_an_unterminated_final_frame() {
    let mut d = SseDecoder::new();
    assert!(d.push(b"data: {\"a\":1}").is_empty());
    assert_eq!(
        d.finish().as_slice(),
        &[SseEvent::Event {
            event: None,
            data: "{\"a\":1}".into()
        }]
    );
}

#[test]
fn unrecognized_frames_leave_the_state_unrecognized() {
    // This is the flag that drives the "server ignored stream:true" fallback.
    let d = OpenAiDialect::new();
    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    for ev in decoder.push(b"data: {\"totally\":\"different\"}\n\n") {
        d.apply_stream_event(&mut state, ev).unwrap();
    }
    assert!(!state.recognized);

    let mut state = StreamState::new();
    let mut decoder = SseDecoder::new();
    for ev in decoder.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n") {
        d.apply_stream_event(&mut state, ev).unwrap();
    }
    assert!(state.recognized);
}

// ===========================================================================
// Client-level: provider resolution, no network
// ===========================================================================

#[test]
fn client_prepares_every_catalog_provider() {
    let mut prepared = 0usize;
    for p in catalog::providers() {
        let model = p.models.first().map(|m| m.id).unwrap_or("some-model");
        let req = LlmRequest::new(model, "hi");
        let mut cfg = ProviderConfig::new(p.id).with_auth(p.auth);
        if p.base_url.is_empty() {
            // custom and edrock are user-configured gateways with no
            // sensible default host.
            cfg = cfg.with_base_url("https://example.invalid/v1");
        }
        let prepared_result = dialect_for(p.dialect).build(&req, &cfg);
        match prepared_result {
            Ok(prep) => {
                assert!(prep.url.starts_with("http"), "{}: {}", p.id, prep.url);
                assert_eq!(prep.method, Method::Post, "{}", p.id);
                prepared += 1;
            }
            Err(e) => panic!("{} failed to prepare: {e}", p.id),
        }
    }
    assert!(prepared >= 20, "only {prepared} providers prepared");
}

#[test]
fn client_needs_a_key_for_providers_that_require_one() {
    let client = Client::new().unwrap();
    let err = client
        .prepare(&LlmRequest::new("gpt-4o", "hi"), "openai", None)
        .unwrap_err();
    assert!(matches!(err, LlmError::Auth(_)), "{err}");
    // ...but not for local servers.
    assert!(client
        .prepare(&LlmRequest::new("qwen3:8b", "hi"), "ollama", None)
        .is_ok());
}

#[test]
fn client_rejects_unknown_providers() {
    let client = Client::new().unwrap();
    let err = client
        .prepare(&LlmRequest::new("m", "hi"), "not-a-provider", None)
        .unwrap_err();
    assert!(matches!(err, LlmError::ModelNotFound(_)), "{err}");
}

#[test]
fn client_accepts_a_url_in_place_of_a_provider_id() {
    let client = Client::new().unwrap();
    let p = client
        .prepare(
            &LlmRequest::new("claude-sonnet-5", "hi"),
            "https://api.anthropic.com/v1/messages",
            Some(KEY),
        )
        .unwrap();
    assert_eq!(p.url, "https://api.anthropic.com/v1/messages");
    assert_eq!(header(&p, "x-api-key"), Some(KEY));
}

// ===========================================================================
// Redaction: the credential must never appear in diagnostics
// ===========================================================================

#[test]
fn route_base_only_overrides_the_same_service() {
    let route = "https://opencode.ai/inference/go/anthropic/v1";
    assert!(route_base_should_win(None, route));
    assert!(route_base_should_win(
        Some("https://opencode.ai/inference/go/openai/v1/chat/completions"),
        route
    ));
    // The legacy `api.opencode.ai` default still belongs to the service.
    assert!(route_base_should_win(
        Some("https://api.opencode.ai/v1/chat/completions"),
        "https://opencode.ai/inference/openai/v1"
    ));
    // A user's proxy keeps its own URL.
    assert!(!route_base_should_win(
        Some("https://proxy.example/v1/chat/completions"),
        route
    ));
    // A different scheme or port is a different destination.
    assert!(!route_base_should_win(
        Some("http://opencode.ai/inference/go/openai/v1/chat/completions"),
        route
    ));
    assert!(!route_base_should_win(
        Some("https://opencode.ai:8443/inference/go/openai/v1/chat/completions"),
        route
    ));
    // A lookalike domain is not a subdomain of the real one.
    assert!(!route_base_should_win(
        Some("https://opencode.ai.evil.test/v1/chat/completions"),
        route
    ));
}

#[test]
fn a_key_never_leaks_into_debug_output() {
    let client = Client::new().unwrap();
    for provider in ["openai", "anthropic", "gemini", "azure-openai", "groq"] {
        let req = LlmRequest::new("gpt-4o", "hi").with_stream(true);
        let prepared = client
            .prepare(&req, provider, Some(KEY))
            .unwrap_or_else(|e| panic!("{provider}: {e}"));

        // The credential IS applied...
        let has_credential = prepared
            .headers
            .iter()
            .any(|(k, v)| is_secret_header(k) && v.contains(KEY));
        assert!(has_credential, "{provider}: expected a credential header");

        // ...and does not appear anywhere in the debug rendering.
        let dbg = format!("{prepared:?}");
        assert!(
            !dbg.contains(KEY),
            "{provider} Debug leaked the key:\n{dbg}"
        );
        assert!(dbg.contains("***"), "{provider} Debug should show a mask");
        assert_eq!(dbg.matches(KEY).count(), 0);
    }
}

#[test]
fn a_key_never_leaks_into_a_request_url() {
    let cfg = ProviderConfig::new("gemini")
        .with_auth(AuthStyle::QueryKey)
        .with_key(Some(KEY.to_string()));
    let prepared = dialect_for(DialectId::Gemini)
        .build(&LlmRequest::new("gemini-3.5-pro", "hi"), &cfg)
        .unwrap();
    // QueryKey has to put the key in the URL; redaction is what keeps it out
    // of logs.
    assert!(prepared.url.contains("key="));
    let logged = redact_url(&prepared.url);
    assert!(!logged.contains(KEY), "{logged}");
    assert!(!format!("{prepared:?}").contains(KEY));
}

#[test]
fn errors_from_a_bad_body_do_not_leak_the_key() {
    let body = format!("invalid api key: {KEY}");
    let err = LlmError::from_status(401, &body, None);
    assert!(!err.to_string().contains(KEY), "{err}");
    assert!(!format!("{err:?}").contains(KEY), "{err:?}");
}

// ===========================================================================
// Cross-cutting
// ===========================================================================

#[test]
fn response_is_identical_whether_streamed_or_not() {
    let body = json!({
        "choices": [{
            "message": {
                "role": "assistant",
                "content": "Reading.",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "view_file", "arguments": "{\"path\":\"a.rs\"}" }
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
    });
    let streamed = feed(
        &OpenAiDialect::new(),
        &[
            "data: {\"choices\":[{\"delta\":{\"content\":\"Reading.\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"view_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}\n\n",
            "data: [DONE]\n\n",
        ],
    );
    let direct = OpenAiDialect::new().parse(&body).unwrap();
    assert_eq!(streamed.text, direct.text);
    assert_eq!(streamed.tool_calls, direct.tool_calls);
    assert_eq!(streamed.finish_reason, direct.finish_reason);
    assert_eq!(streamed.usage, direct.usage);
}

#[test]
fn cost_estimation_uses_the_per_model_table_not_a_flat_rate() {
    let cheap = estimate_call_cost_usd("gemini-3.5-flash-lite", 100_000, 10_000).unwrap();
    let dear = estimate_call_cost_usd("claude-opus-4-1", 100_000, 10_000).unwrap();
    assert!(
        dear > cheap * 100.0,
        "pricing must actually discriminate: cheap={cheap} dear={dear}"
    );
    // The old flat rate charged every model 2 USD/Mtok in *both* directions.
    // 750k fresh input @ 15 + 250k cached @ 1.5, zero output.
    let opus = estimate_call_cost_usd("claude-opus-4-1", 1_000_000, 0).unwrap();
    assert!((opus - 11.625).abs() < 1e-9, "{opus}");
}

#[test]
fn context_windows_come_from_the_catalog() {
    assert_eq!(context_window_for("claude-sonnet-5"), 1_000_000);
    assert_eq!(context_window_for("gemini-3.5-pro"), 1_048_576);
    assert_eq!(context_window_for("qwen3-coder:30b"), 262_144);
    assert_eq!(
        context_window_for("lm-studio/qwen2.5-coder-32b-instruct"),
        32_768
    );
}

#[test]
fn every_dialect_reports_its_capabilities_coherently() {
    for id in [
        DialectId::OpenAi,
        DialectId::Responses,
        DialectId::Anthropic,
        DialectId::Gemini,
        DialectId::Local,
    ] {
        let d = dialect_for(id);
        assert_eq!(d.kind(), id);
        assert_eq!(d.id(), id.as_str());
        assert!(d.supports_native_tools());
        // Parallel tool calls are only claimed where the wire format supports
        // them, and all five do after the multi-call fixes.
        assert!(d.supports_parallel_tool_calls(), "{id:?}");
        assert!(d.default_max_output("unknown-model") > 0);
    }
    assert_eq!(OpenAiDialect::new().default_max_output("auto"), 32_768);
    assert_eq!(ResponsesDialect::new().default_max_output("auto"), 32_768);
}
/// `retry-after` in its HTTP-date form, which the seconds-only parser used to
/// discard. RFC 9110 allows both, so a client that only reads the number
/// silently ignores a server that is being precise about when to come back.
///
/// The civil-from-days arithmetic is hand-rolled to avoid a date-time
/// dependency, which is exactly the kind of thing that is wrong until pinned -
/// so it is pinned against dates whose epoch offsets are known exactly.
#[test]
fn retry_after_accepts_the_http_date_form() {
    // 1994-11-06T08:49:37Z is 784111777 seconds after the Unix epoch, and
    // 1970-01-01 is day 0. These two bracket the algorithm at both ends.
    let epoch =
        httpdate_parse("Thu, 01 Jan 1970 00:00:00 GMT").expect("the epoch itself must parse");
    assert_eq!(epoch, std::time::UNIX_EPOCH);

    let known = httpdate_parse("Sun, 06 Nov 1994 08:49:37 GMT").expect("must parse");
    assert_eq!(
        known
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        784_111_777,
        "civil-from-days must land on the real epoch offset"
    );

    // A leap day, which is where an off-by-one in the day count shows up.
    let leap = httpdate_parse("Sat, 29 Feb 2020 12:00:00 GMT").expect("leap day must parse");
    assert_eq!(
        leap.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        1_582_977_600
    );

    // Unrecognised input is None so the caller falls back to its own schedule,
    // never a silently wrong delay.
    assert_eq!(httpdate_parse("not a date"), None);
    assert_eq!(httpdate_parse("Sun, 06 Zzz 1994 08:49:37 GMT"), None);
    assert_eq!(
        httpdate_parse("06 Nov 1994 08:49:37"),
        None,
        "the weekday is required"
    );
    assert_eq!(httpdate_parse(""), None);

    // A date before the epoch is not representable as a delay, so it is rejected
    // rather than wrapped into a huge `u64` - which would turn "retry now" into
    // "retry in five billion years".
    assert_eq!(httpdate_parse("Fri, 13 Dec 1901 20:45:52 GMT"), None);
}

// --- stream stall detection -------------------------------------------------
//
// A streaming turn has no natural deadline: it may run as long as the model
// keeps producing, so an overall timeout would kill long legitimate answers.
// What it must not be allowed to do is stall. These pin the three outcomes of
// `next_with_idle` apart, because collapsing any two of them is a real bug:
// treating a stall as a clean end silently truncates the answer, and treating
// a clean end as a stall turns every finished stream into an error.

type FakeChunk = Result<Vec<u8>, reqwest::Error>;

/// Never yields: stands in for a provider that accepted the connection,
/// returned headers, and then went quiet without ending the response.
fn stalled_after(first: Option<Vec<u8>>) -> impl futures::Stream<Item = FakeChunk> + Unpin {
    let head = first.into_iter().map(Ok);
    futures::stream::iter(head).chain(futures::stream::pending())
}

#[tokio::test]
async fn idle_stall_becomes_a_retryable_timeout() {
    let mut s = stalled_after(Some(b"data: partial\n\n".to_vec()));
    let idle = Duration::from_millis(60);

    // The first chunk arrives; the gap after it does not.
    let got = next_with_idle(&mut s, idle).await.unwrap();
    assert_eq!(got.unwrap(), b"data: partial\n\n".to_vec());

    let err = next_with_idle(&mut s, idle).await.unwrap_err();
    assert!(
        matches!(err, LlmError::Timeout(_)),
        "a mid-stream gap must be a Timeout, got {err:?}"
    );
    // Retryable, so run_loop resends rather than surfacing a dead turn. This is
    // the whole point: the stall is a transport fault, not a model failure.
    assert!(
        err.is_retryable(),
        "stalls must stay retryable or a stalled provider permanently breaks the session"
    );
    assert_eq!(
        err.status(),
        Some(408),
        "a stall reports as a request timeout"
    );
    let rendered = format!("{err}");
    assert!(!rendered.is_empty(), "and stays legible in the UI");
    assert!(
        !rendered.contains(KEY),
        "without leaking the credential into a surfaced error"
    );
}

/// A provider can keep a request open with SSE comments forever. They are
/// transport noise, not model progress, so the stall clock must not move for
/// them. Only a complete data/bare line (or a buffered partial one) counts.
#[test]
fn sse_comments_are_not_semantic_stream_activity() {
    let mut decoder = SseDecoder::new();

    let (events, semantic) = decoder.push_with_activity(b": keep-alive\n\n");
    assert_eq!(events, vec![SseEvent::Comment(" keep-alive".into())]);
    assert!(!semantic, "a keep-alive comment is not payload progress");

    let (events, semantic) = decoder.push_with_activity(b": another\n");
    assert_eq!(events, vec![SseEvent::Comment(" another".into())]);
    assert!(!semantic, "a second comment is still not progress");

    let (events, semantic) = decoder.push_with_activity(b"data: {\"ok\":true}\n\n");
    assert!(semantic, "an SSE data frame is payload progress");
    assert!(matches!(events.as_slice(), [SseEvent::Event { data, .. }] if data.contains("ok")));
}

/// A JSON frame split across chunks is payload activity even before its line
/// terminator arrives, otherwise a slow provider looks stalled while it is
/// actually sending.
#[test]
fn a_partial_data_frame_counts_as_activity_but_a_partial_comment_does_not() {
    let mut decoder = SseDecoder::new();
    let (events, semantic) = decoder.push_with_activity(b"data: {\"partial\":");
    assert!(events.is_empty());
    assert!(semantic, "a partial data line is still payload");

    let mut decoder = SseDecoder::new();
    let (events, semantic) = decoder.push_with_activity(b": par");
    assert!(events.is_empty());
    assert!(!semantic, "a partial comment is still only a comment");
}

/// The idle deadline is anchored to semantic activity only. Eight seconds of
/// comments inside a ten-second budget leave two seconds, not a fresh ten.
#[test]
fn comments_do_not_extend_the_idle_deadline() {
    let t0 = std::time::Instant::now();
    let mut budget = IdleBudget::new(Duration::from_secs(10));
    budget.observe_at(t0, true, 0);
    assert_eq!(budget.remaining_at(t0), Duration::from_secs(10));

    budget.observe_at(t0 + Duration::from_secs(8), false, 1);
    assert_eq!(
        budget.remaining_at(t0 + Duration::from_secs(8)),
        Duration::from_secs(2),
        "a comment must not reset the stall clock"
    );

    budget.observe_at(t0 + Duration::from_secs(8), true, 0);
    assert_eq!(
        budget.remaining_at(t0 + Duration::from_secs(8)),
        Duration::from_secs(10),
        "real payload does reset it"
    );
}

/// The surfaced error explains that the provider was alive enough to send
/// keep-alives but not alive enough to answer.
#[test]
fn a_comment_only_stall_names_the_ignored_keep_alives() {
    let mut budget = IdleBudget::new(Duration::from_secs(120));
    budget.observe_at(std::time::Instant::now(), false, 3);
    let rendered = budget.stall_error().to_string();
    assert!(rendered.contains("mid-stream"), "{rendered}");
    assert!(rendered.contains("3 SSE keep-alive comments"), "{rendered}");
}

/// End-to-end version of the semantic-idle rule: a provider that only sends
/// `: ping` comments every 40ms is still stalled at the 120ms budget. If the
/// decoder treated comments as activity, the loop would keep resetting the
/// deadline and never time out.
#[tokio::test]
async fn keepalive_comments_cannot_hold_a_dead_stream_open() {
    let idle = Duration::from_millis(120);
    let mut budget = IdleBudget::new(idle);
    let mut decoder = SseDecoder::new();
    let mut stream = Box::pin(futures::stream::unfold(0u32, |n| async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        Some((Ok::<_, reqwest::Error>(b": ping\n\n".to_vec()), n + 1))
    }));

    let started = std::time::Instant::now();
    let mut timed_out = false;
    for _ in 0..10 {
        match next_with_idle(&mut stream, budget.remaining()).await {
            Ok(Some(chunk)) => {
                let (events, semantic) = decoder.push_with_activity(&chunk);
                let comments = events
                    .iter()
                    .filter(|event| matches!(event, SseEvent::Comment(_)))
                    .count() as u64;
                budget.observe(semantic, comments);
            }
            Ok(None) => panic!("the fake provider never ends its stream"),
            Err(LlmError::Timeout(_)) => {
                timed_out = true;
                break;
            }
            Err(other) => panic!("unexpected transport error: {other:?}"),
        }
    }
    assert!(
        timed_out,
        "comments must not reset the semantic idle deadline"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the test should not hang if the budget is wrong"
    );
}

/// The header wait used to be unbounded: `connect_timeout` only covers the TCP
/// handshake, and the stream deliberately has no total timeout. A server that
/// accepts the request and never sends headers held the turn forever.
#[tokio::test]
async fn response_headers_are_bounded_by_the_idle_budget() {
    use tokio::io::AsyncReadExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        // Accept the request, then never write a status line.
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(socket);
    });

    let mut client = Client::new().unwrap();
    client.idle_timeout = Duration::from_millis(150);
    let req = LlmRequest::new("gpt-4o-mini", "hello");
    let endpoint = format!("http://{addr}");
    let started = std::time::Instant::now();
    let err = client
        .stream(&req, &endpoint, Some("test-key"), |_| {})
        .await
        .unwrap_err();

    assert!(
        matches!(err, LlmError::Timeout(_)),
        "a missing header phase must be a retryable timeout, got {err:?}"
    );
    assert!(err.is_retryable());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "header wait must not outlive the idle budget"
    );
    server.abort();
}

/// An error response is parsed from its headers/status first. If the body
/// never finishes, the status and `retry-after` must still survive so the
/// caller can back off correctly instead of hanging or forgetting the delay.
#[tokio::test]
async fn a_stalled_error_body_keeps_the_status_and_retry_after() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(
                b"HTTP/1.1 429 Too Many Requests\r\n\
                  Retry-After: 2\r\n\
                  Content-Length: 1000\r\n\
                  Content-Type: text/plain\r\n\
                  \r\n\
                  partial",
            )
            .await
            .unwrap();
        socket.flush().await.unwrap();
        // Headers are complete, body is not, and the connection stays open.
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(socket);
    });

    let mut client = Client::new().unwrap();
    client.idle_timeout = Duration::from_millis(150);
    let req = LlmRequest::new("gpt-4o-mini", "hello");
    let endpoint = format!("http://{addr}");
    let started = std::time::Instant::now();
    let err = client
        .stream(&req, &endpoint, Some("test-key"), |_| {})
        .await
        .unwrap_err();

    match err {
        LlmError::RateLimited {
            retry_after,
            detail,
        } => {
            assert_eq!(
                retry_after,
                Some(2),
                "the Retry-After header must survive a stalled body"
            );
            assert!(
                detail.contains("not received"),
                "the body timeout must be visible: {detail}"
            );
        }
        other => panic!("expected a rate-limit error, got {other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "error-body wait must not outlive the idle budget"
    );
    server.abort();
}

#[tokio::test]
async fn stall_before_any_byte_is_also_caught() {
    // A provider can stall before the first token, which is indistinguishable
    // from a long reasoning pause except by duration. The gap budget has to
    // cover that window too.
    let mut s = stalled_after(None);
    let err = next_with_idle(&mut s, Duration::from_millis(60))
        .await
        .unwrap_err();
    assert!(matches!(err, LlmError::Timeout(_)), "got {err:?}");
}

#[tokio::test]
async fn clean_end_of_stream_is_not_a_stall() {
    // Ends normally and promptly. Reporting a stall here would turn every
    // completed stream into an error.
    let mut s = futures::stream::iter(vec![Ok(b"a".to_vec()), Ok(b"b".to_vec())]);
    let idle = Duration::from_secs(30);

    assert_eq!(
        next_with_idle(&mut s, idle).await.unwrap().unwrap(),
        b"a".to_vec()
    );
    assert_eq!(
        next_with_idle(&mut s, idle).await.unwrap().unwrap(),
        b"b".to_vec()
    );
    assert!(
        next_with_idle(&mut s, idle).await.unwrap().is_none(),
        "an exhausted stream is a clean end, not a stall"
    );
}
