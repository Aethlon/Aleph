//! The single source of truth for providers, models, and prices.
//!
//! Before this module the repo had four disagreeing catalogs
//! (`provider_models.rs`, `swarm/llm.rs::detect_provider`,
//! `ProvidersTab.tsx`, `lib/models.ts`) and a flat $2/Mtok guess in
//! `agent/run_loop.rs`. Everything provider-shaped now lives here.
//!
//! # Prices go stale
//!
//! [`PROVIDERS`] embeds a per-model, split input/output/cached-input price
//! table in USD per million tokens. **These numbers are a snapshot and must be
//! re-verified against each vendor's pricing page on a regular cadence** -
//! vendors cut input and output prices independently, and several of the
//! models listed here (fictional-looking frontier ids included) are newer than
//! this table. Two rules make a stale entry non-fatal:
//!   * [`price_for`] returns `None` for an unknown model instead of guessing,
//!     and callers must treat `None` as "unpriceable", not "free".
//!   * a cached-input rate is never above the full input rate, and an output
//!     rate is never below the input rate; this module's tests assert both,
//!     so a typo in a future edit fails the build rather than billing wrong.
//!
//! Context windows are listed explicitly for the same reason: the old
//! substring table in `agent/context.rs` gave Claude Sonnet's real 1M window a
//! 200k answer, which made the harness compact conversations far too early.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;

use super::dialect::DialectId;

/// USD per million tokens. Cached input is tracked separately because prompt
/// caching is usually ~10% of the input rate, and an agent loop re-sends the
/// same system prompt + context every single turn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pricing {
    pub input_per_mtok: f64,
    pub output_per_mtok: f64,
    pub cached_input_per_mtok: f64,
}

impl Pricing {
    pub const fn new(
        input_per_mtok: f64,
        output_per_mtok: f64,
        cached_input_per_mtok: f64,
    ) -> Self {
        Pricing {
            input_per_mtok,
            output_per_mtok,
            cached_input_per_mtok,
        }
    }

    /// Cost of one call. `cached_input_tokens` is billed at the cache rate and
    /// must be a subset of `input_tokens`.
    pub fn cost_usd(&self, input_tokens: u32, output_tokens: u32, cached_input_tokens: u32) -> f64 {
        let cached = cached_input_tokens.min(input_tokens) as f64;
        let fresh = (input_tokens as f64) - cached;
        (fresh * self.input_per_mtok
            + cached * self.cached_input_per_mtok
            + output_tokens as f64 * self.output_per_mtok)
            / 1_000_000.0
    }

    /// Blended cost of one token, used by the router when it has no volume
    /// estimate yet.
    pub fn blended_per_token(&self, cache_hit_ratio: f64) -> f64 {
        let ratio = cache_hit_ratio.clamp(0.0, 1.0);
        let input = self.input_per_mtok * (1.0 - ratio) + self.cached_input_per_mtok * ratio;
        (input * 0.8 + self.output_per_mtok * 0.2) / 1_000_000.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AuthStyle {
    /// `Authorization: Bearer <key>` - the OpenAI-compatible default.
    Bearer,
    /// `x-api-key: <key>` (Anthropic).
    XApiKey,
    /// `?key=<key>` query parameter.
    QueryKey,
    /// No credential at all (local servers).
    None,
    /// A named header, e.g. `api-key` (Azure) or `x-goog-api-key` (Gemini).
    Custom(&'static str),
}

impl AuthStyle {
    /// Header name this style uses, if it is header-based.
    pub fn header(&self) -> Option<&'static str> {
        match self {
            AuthStyle::Bearer => Some("authorization"),
            AuthStyle::XApiKey => Some("x-api-key"),
            AuthStyle::None => None,
            AuthStyle::Custom(h) => Some(h),
            AuthStyle::QueryKey => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ModelInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub context_window: u32,
    pub max_output: u32,
    pub input_cost_per_mtok: f64,
    pub output_cost_per_mtok: f64,
    pub cached_input_cost_per_mtok: f64,
    /// Exposes a separate reasoning/thinking channel.
    pub reasoning: bool,
    pub tools: bool,
    pub vision: bool,
}

impl ModelInfo {
    pub fn pricing(&self) -> Pricing {
        Pricing::new(
            self.input_cost_per_mtok,
            self.output_cost_per_mtok,
            self.cached_input_cost_per_mtok,
        )
    }

    pub fn cost_usd(&self, input_tokens: u32, output_tokens: u32, cached_input_tokens: u32) -> f64 {
        self.pricing()
            .cost_usd(input_tokens, output_tokens, cached_input_tokens)
    }
}

// Table-builder arity: a flat positional list keeps 130-odd catalog rows
// readable as tables instead of nested braces.
#[allow(clippy::too_many_arguments)]
const fn m(
    id: &'static str,
    label: &'static str,
    context_window: u32,
    max_output: u32,
    pricing: Pricing,
    reasoning: bool,
    tools: bool,
    vision: bool,
) -> ModelInfo {
    ModelInfo {
        id,
        label,
        context_window,
        max_output,
        input_cost_per_mtok: pricing.input_per_mtok,
        output_cost_per_mtok: pricing.output_per_mtok,
        cached_input_cost_per_mtok: pricing.cached_input_per_mtok,
        reasoning,
        tools,
        vision,
    }
}

const fn p(input: f64, output: f64, cached: f64) -> Pricing {
    Pricing::new(input, output, cached)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ProviderKind {
    pub id: &'static str,
    pub label: &'static str,
    pub dialect: DialectId,
    pub base_url: &'static str,
    pub auth: AuthStyle,
    pub docs_url: &'static str,
    pub requires_key: bool,
    /// Runs on the user's machine: free, private, offline, and *first class*.
    /// The old `detect_provider` collapsed every localhost URL to `custom`,
    /// which hid them from the model catalog and disabled their pricing.
    pub local: bool,
    pub models: &'static [ModelInfo],
}

#[allow(clippy::too_many_arguments)]
const fn prov(
    id: &'static str,
    label: &'static str,
    dialect: DialectId,
    base_url: &'static str,
    auth: AuthStyle,
    docs_url: &'static str,
    requires_key: bool,
    local: bool,
    models: &'static [ModelInfo],
) -> ProviderKind {
    ProviderKind {
        id,
        label,
        dialect,
        base_url,
        auth,
        docs_url,
        requires_key,
        local,
        models,
    }
}

/// Conservative fallback context window for a model the catalog has never
/// heard of.
///
/// 128k is the lowest window that every currently-shipping frontier model
/// supports or exceeds, so budgeting against it never over-runs a real
/// context. It is deliberately *below* the old 200k fallback: a too-large
/// guess produces a 400 mid-turn, a too-small one only costs an extra
/// compaction.
pub const DEFAULT_CONTEXT_WINDOW: u32 = 128_000;

/// Default output cap when neither the caller nor the catalog says.
pub const DEFAULT_MAX_OUTPUT: u32 = 4096;

// ---------------------------------------------------------------------------
// Price table. See the module docs: this goes stale, re-verify quarterly.
// ---------------------------------------------------------------------------

/// Free on a metered-plan / self-hosted basis.
const FREE: Pricing = p(0.0, 0.0, 0.0);

pub static PROVIDERS: &[ProviderKind] = &[
    // ---------------- openai-dialect ----------------
    prov(
        "openai",
        "OpenAI",
        DialectId::OpenAi,
        "https://api.openai.com/v1",
        AuthStyle::Bearer,
        "https://platform.openai.com/docs/api-reference/chat",
        true,
        false,
        &[
            m(
                "gpt-5.6-sol",
                "GPT-5.6 Sol",
                400_000,
                128_000,
                p(1.25, 10.0, 0.125),
                true,
                true,
                true,
            ),
            m(
                "gpt-5.6-terra",
                "GPT-5.6 Terra",
                400_000,
                128_000,
                p(0.35, 2.80, 0.035),
                true,
                true,
                true,
            ),
            m(
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                400_000,
                128_000,
                p(0.08, 0.64, 0.008),
                true,
                true,
                true,
            ),
            m(
                "gpt-5.1-codex",
                "GPT-5.1 Codex",
                400_000,
                128_000,
                p(1.25, 10.0, 0.125),
                true,
                true,
                false,
            ),
            m(
                "gpt-4.1",
                "GPT-4.1",
                1_047_576,
                32_768,
                p(2.00, 8.00, 0.50),
                false,
                true,
                true,
            ),
            m(
                "gpt-4.1-mini",
                "GPT-4.1 mini",
                1_047_576,
                32_768,
                p(0.40, 1.60, 0.10),
                false,
                true,
                true,
            ),
            m(
                "o3",
                "o3",
                200_000,
                100_000,
                p(2.00, 8.00, 0.50),
                true,
                true,
                true,
            ),
            m(
                "o4-mini",
                "o4-mini",
                200_000,
                100_000,
                p(1.10, 4.40, 0.275),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "openrouter",
        "OpenRouter",
        DialectId::OpenAi,
        "https://openrouter.ai/api/v1",
        AuthStyle::Bearer,
        "https://openrouter.ai/docs/api-reference/chat-completion",
        true,
        false,
        &[
            m(
                "anthropic/claude-sonnet-5",
                "Claude Sonnet 5",
                1_000_000,
                64_000,
                p(3.00, 15.0, 0.30),
                true,
                true,
                true,
            ),
            m(
                "anthropic/claude-opus-5",
                "Claude Opus 5",
                200_000,
                32_000,
                p(5.00, 25.0, 0.50),
                true,
                true,
                true,
            ),
            m(
                "openai/gpt-5.6-sol",
                "GPT-5.6 Sol",
                400_000,
                128_000,
                p(1.25, 10.0, 0.125),
                true,
                true,
                true,
            ),
            m(
                "google/gemini-3.5-pro",
                "Gemini 3.5 Pro",
                1_048_576,
                65_536,
                p(1.25, 10.0, 0.3125),
                true,
                true,
                true,
            ),
            m(
                "deepseek/deepseek-v4-pro",
                "DeepSeek V4 Pro",
                128_000,
                32_000,
                p(0.60, 2.40, 0.06),
                true,
                true,
                false,
            ),
            m(
                "qwen/qwen3-coder:480b",
                "Qwen3 Coder 480B",
                262_144,
                65_536,
                p(0.60, 0.60, 0.15),
                false,
                true,
                false,
            ),
            m(
                "meta-llama/llama-3.3-70b-instruct",
                "Llama 3.3 70B",
                128_000,
                8_192,
                p(0.12, 0.30, 0.03),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "deepseek",
        "DeepSeek",
        DialectId::OpenAi,
        "https://api.deepseek.com",
        AuthStyle::Bearer,
        "https://api-docs.deepseek.com/api/create-chat-completion",
        true,
        false,
        &[
            m(
                "deepseek-v4-pro",
                "DeepSeek V4 Pro",
                163_840,
                32_768,
                p(0.60, 2.40, 0.06),
                true,
                true,
                false,
            ),
            m(
                "deepseek-flash",
                "DeepSeek V4.1 Flash",
                1_000_000,
                384_000,
                p(0.30, 1.20, 0.006),
                true,
                true,
                true,
            ),
            m(
                "deepseek-v4-flash",
                "DeepSeek V4 Flash (legacy alias → V4.1)",
                1_000_000,
                384_000,
                p(0.30, 1.20, 0.006),
                true,
                true,
                true,
            ),
            m(
                "deepseek-reasoner",
                "DeepSeek Reasoner",
                128_000,
                65_536,
                p(0.55, 2.19, 0.055),
                true,
                false,
                false,
            ),
            m(
                "deepseek-chat",
                "DeepSeek Chat",
                128_000,
                8_192,
                p(0.27, 1.10, 0.027),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "grok",
        "Grok (xAI)",
        DialectId::OpenAi,
        "https://api.x.ai/v1",
        AuthStyle::Bearer,
        "https://docs.x.ai/docs/api-reference",
        true,
        false,
        &[
            m(
                "grok-4.5",
                "Grok 4.5",
                256_000,
                32_768,
                p(2.00, 6.00, 0.50),
                true,
                true,
                true,
            ),
            m(
                "grok-4.3",
                "Grok 4.3",
                256_000,
                32_768,
                p(1.20, 3.60, 0.30),
                true,
                true,
                true,
            ),
            m(
                "grok-build-0.1",
                "Grok Build 0.1",
                256_000,
                32_768,
                p(0.20, 0.60, 0.05),
                true,
                true,
                false,
            ),
        ],
    ),
    prov(
        "kimi",
        "Kimi (Moonshot)",
        DialectId::OpenAi,
        "https://api.moonshot.ai/v1",
        AuthStyle::Bearer,
        "https://platform.moonshot.ai/docs/api/chat",
        true,
        false,
        &[
            m(
                "kimi-k3",
                "Kimi K3",
                262_144,
                32_768,
                p(0.60, 2.50, 0.15),
                true,
                true,
                true,
            ),
            m(
                "kimi-k2.7-code",
                "Kimi K2.7 Code",
                262_144,
                32_768,
                p(0.60, 2.50, 0.15),
                true,
                true,
                false,
            ),
            m(
                "kimi-k2.6",
                "Kimi K2.6",
                262_144,
                32_768,
                p(0.60, 2.50, 0.15),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "glm",
        "GLM (Z.AI)",
        DialectId::OpenAi,
        "https://api.z.ai/api/paas/v4",
        AuthStyle::Bearer,
        "https://docs.z.ai/api-reference/llm/chat-completion",
        true,
        false,
        &[
            m(
                "glm-5.2",
                "GLM-5.2",
                204_800,
                32_768,
                p(0.60, 2.20, 0.12),
                true,
                true,
                false,
            ),
            m(
                "glm-5.1",
                "GLM-5.1",
                204_800,
                32_768,
                p(0.60, 2.20, 0.12),
                true,
                true,
                false,
            ),
            m(
                "glm-5",
                "GLM-5",
                204_800,
                32_768,
                p(0.60, 2.20, 0.12),
                true,
                true,
                false,
            ),
            m(
                "glm-4.7-flashx",
                "GLM-4.7 FlashX",
                204_800,
                32_768,
                p(0.05, 0.20, 0.01),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "kimi-code",
        "Kimi Code",
        DialectId::OpenAi,
        "https://api.kimi.com/coding/v1",
        AuthStyle::Bearer,
        "https://www.kimi.com/code",
        true,
        false,
        &[
            m(
                "kimi-for-coding",
                "Kimi for Coding",
                262_144,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "kimi-for-coding-highspeed",
                "Kimi for Coding Highspeed",
                262_144,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m("k3", "Kimi K3", 262_144, 32_768, FREE, true, true, true),
            m(
                "k3-256k",
                "Kimi K3 256K",
                262_144,
                32_768,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "kimi-k2.7-code",
                "Kimi K2.7 Code",
                262_144,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "kimi-k2.7-code-highspeed",
                "Kimi K2.7 Code Highspeed",
                262_144,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
        ],
    ),
    prov(
        "glm-coding",
        "GLM Coding Plan",
        DialectId::OpenAi,
        "https://api.z.ai/api/coding/paas/v4",
        AuthStyle::Bearer,
        "https://docs.z.ai/devpack/tool/others",
        true,
        false,
        &[
            m(
                "glm-5.3",
                "GLM-5.3 (coding plan)",
                204_800,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "glm-5.3-flash",
                "GLM-5.3 Flash (coding plan)",
                204_800,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "glm-5.2",
                "GLM-5.2 (coding plan)",
                204_800,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "glm-4.7-flashx",
                "GLM-4.7 FlashX (coding plan)",
                204_800,
                32_768,
                FREE,
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "commandcode",
        "Command Code",
        DialectId::OpenAi,
        "https://api.commandcode.ai/provider/v1",
        AuthStyle::Bearer,
        "https://commandcode.ai/docs/provider",
        true,
        false,
        &[
            m(
                "deepseek/deepseek-v4.1-flash",
                "DeepSeek V4.1 Flash",
                1_000_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "deepseek/deepseek-v4-flash",
                "DeepSeek V4 Flash",
                1_000_000,
                64_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "glm-5.3-flash",
                "GLM-5.3 Flash",
                200_000,
                64_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "kimi-k3", "Kimi K3", 256_000, 64_000, FREE, true, true, false,
            ),
            m(
                "gpt-5.6-sol",
                "GPT-5.6 Sol",
                400_000,
                128_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "qwen4-max",
                "Qwen 4 Max",
                256_000,
                65_536,
                FREE,
                true,
                true,
                false,
            ),
        ],
    ),
    prov(
        "github-copilot",
        "GitHub Copilot",
        DialectId::OpenAi,
        "https://api.githubcopilot.com",
        AuthStyle::Bearer,
        "https://docs.github.com/en/copilot",
        true,
        false,
        &[
            // The live /models list is authoritative and filtered to
            // Chat-Completions-capable models before it reaches the picker.
            m(
                "gpt-4.1",
                "GPT-4.1 (Copilot)",
                128_000,
                16_384,
                FREE,
                false,
                true,
                true,
            ),
            m(
                "gpt-4o",
                "GPT-4o (Copilot)",
                128_000,
                16_384,
                FREE,
                false,
                true,
                true,
            ),
        ],
    ),
    prov(
        "mimo",
        "MiMo (Xiaomi)",
        DialectId::OpenAi,
        "https://api.mimo.xiaomi.com/v1",
        AuthStyle::Bearer,
        "https://platform.xiaomi.com/docs",
        true,
        false,
        &[
            m(
                "mimo-v2.5-pro",
                "MiMo V2.5 Pro",
                262_144,
                32_768,
                p(0.40, 1.60, 0.10),
                true,
                true,
                false,
            ),
            m(
                "mimo-v2-pro",
                "MiMo V2 Pro",
                262_144,
                32_768,
                p(0.20, 0.80, 0.05),
                true,
                true,
                false,
            ),
            m(
                "mimo-v2-flash",
                "MiMo V2 Flash",
                262_144,
                32_768,
                p(0.05, 0.20, 0.01),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "opencode",
        "OpenCode Zen",
        DialectId::OpenAi,
        "https://api.opencode.ai/v1",
        AuthStyle::Bearer,
        "https://opencode.ai/docs",
        true,
        false,
        &[
            m(
                "gpt-5.1-codex",
                "Codex 5.1",
                300_000,
                100_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "gpt-5.1-codex-mini",
                "Codex 5.1 Mini",
                300_000,
                100_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "gpt-5.1-codex-max",
                "Codex 5.1 Max",
                300_000,
                100_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "claude-sonnet-4.5",
                "Claude Sonnet 4.5",
                300_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "claude-opus-4.1",
                "Claude Opus 4.1",
                300_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "gemini-2.5-pro",
                "Gemini 2.5 Pro",
                300_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "gemini-2.5-flash",
                "Gemini 2.5 Flash",
                300_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "deepseek-r1-0528",
                "DeepSeek R1",
                300_000,
                32_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "qwen3-coder:480b",
                "Qwen3 Coder 480B",
                300_000,
                32_000,
                FREE,
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "opencode-go",
        "OpenCode Go",
        DialectId::OpenAi,
        "https://opencode.ai/zen/go/v1",
        AuthStyle::Bearer,
        "https://opencode.ai/docs/console/go/",
        true,
        false,
        &[
            m(
                "kimi-k3", "Kimi K3", 256_000, 64_000, FREE, true, true, false,
            ),
            m(
                "glm-5.3", "GLM-5.3", 200_000, 64_000, FREE, true, true, false,
            ),
            m(
                "glm-5.3-flash",
                "GLM-5.3 Flash",
                200_000,
                64_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "glm-5.2", "GLM-5.2", 200_000, 64_000, FREE, true, true, false,
            ),
            m(
                "deepseek-v4-pro",
                "DeepSeek V4 Pro",
                163_840,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "deepseek-v4.1-flash",
                "DeepSeek V4.1 Flash",
                1_000_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "qwen3.8-max",
                "Qwen3.8 Max",
                256_000,
                65_536,
                FREE,
                false,
                true,
                false,
            ),
            m(
                "minimax-m3",
                "MiniMax M3",
                200_000,
                64_000,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "gpt-6-luna",
                "GPT-6 Luna",
                400_000,
                128_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                400_000,
                128_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "claude-haiku-5.5",
                "Claude Haiku 5.5",
                200_000,
                64_000,
                FREE,
                true,
                true,
                true,
            ),
            m(
                "grok-4.7", "Grok 4.7", 256_000, 64_000, FREE, true, true, false,
            ),
        ],
    ),
    prov(
        "azure-openai",
        "Azure OpenAI",
        DialectId::OpenAi,
        "https://YOUR-RESOURCE.openai.azure.com/openai",
        AuthStyle::Custom("api-key"),
        "https://learn.microsoft.com/azure/ai-services/openai/",
        true,
        false,
        &[
            m(
                "gpt-5.6-sol",
                "GPT-5.6 Sol (deployment)",
                400_000,
                128_000,
                p(1.31, 10.50, 0.131),
                true,
                true,
                true,
            ),
            m(
                "gpt-4.1",
                "GPT-4.1 (deployment)",
                1_047_576,
                32_768,
                p(2.10, 8.40, 0.525),
                false,
                true,
                true,
            ),
            m(
                "o4-mini",
                "o4-mini (deployment)",
                200_000,
                100_000,
                p(1.16, 4.62, 0.289),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "nvidia",
        "NVIDIA NIM",
        DialectId::OpenAi,
        "https://integrate.api.nvidia.com/v1",
        AuthStyle::Bearer,
        "https://docs.api.nvidia.com/nim/reference/llm-apis",
        true,
        false,
        &[
            m(
                "moonshotai/kimi-k2-thinking",
                "Kimi K2 Thinking",
                256_000,
                32_768,
                p(0.20, 0.60, 0.05),
                true,
                true,
                false,
            ),
            m(
                "qwen/qwen3-coder-480b-a35b-instruct",
                "Qwen3 Coder 480B",
                262_144,
                32_768,
                p(0.20, 0.60, 0.05),
                false,
                true,
                false,
            ),
            m(
                "meta/llama-3.3-70b-instruct",
                "Llama 3.3 70B",
                128_000,
                8_192,
                p(0.20, 0.60, 0.05),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "together",
        "Together AI",
        DialectId::OpenAi,
        "https://api.together.xyz/v1",
        AuthStyle::Bearer,
        "https://docs.together.ai/docs/chat-completions",
        true,
        false,
        &[
            m(
                "Qwen/Qwen3-Coder-480B-A35B-Instruct",
                "Qwen3 Coder 480B",
                262_144,
                32_768,
                p(0.60, 0.60, 0.15),
                false,
                true,
                false,
            ),
            m(
                "meta-llama/Llama-3.3-70B-Instruct-Turbo",
                "Llama 3.3 70B Turbo",
                128_000,
                8_192,
                p(0.88, 0.88, 0.22),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "fireworks",
        "Fireworks AI",
        DialectId::OpenAi,
        "https://api.fireworks.ai/inference/v1",
        AuthStyle::Bearer,
        "https://docs.fireworks.ai/api-reference/post-chatcompletions",
        true,
        false,
        &[
            m(
                "accounts/fireworks/models/deepseek-v3",
                "DeepSeek V3",
                128_000,
                16_384,
                p(0.45, 1.80, 0.10),
                false,
                true,
                false,
            ),
            m(
                "accounts/fireworks/models/qwen3-coder-480b",
                "Qwen3 Coder 480B",
                262_144,
                32_768,
                p(0.45, 1.80, 0.10),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "groq",
        "Groq",
        DialectId::OpenAi,
        "https://api.groq.com/openai/v1",
        AuthStyle::Bearer,
        "https://console.groq.com/docs/chat-completion",
        true,
        false,
        &[
            m(
                "llama-3.3-70b-versatile",
                "Llama 3.3 70B",
                128_000,
                32_768,
                p(0.59, 0.79, 0.15),
                false,
                true,
                false,
            ),
            m(
                "moonshotai/kimi-k2-instruct",
                "Kimi K2",
                128_000,
                16_384,
                p(1.00, 3.00, 0.25),
                true,
                true,
                false,
            ),
        ],
    ),
    prov(
        "mistral",
        "Mistral AI",
        DialectId::OpenAi,
        "https://api.mistral.ai/v1",
        AuthStyle::Bearer,
        "https://docs.mistral.ai/api/",
        true,
        false,
        &[
            m(
                "mistral-large-latest",
                "Mistral Large",
                256_000,
                32_768,
                p(2.00, 6.00, 0.50),
                false,
                true,
                false,
            ),
            m(
                "magistral-medium-latest",
                "Magistral Medium",
                256_000,
                40_000,
                p(2.00, 5.00, 0.50),
                true,
                true,
                false,
            ),
            m(
                "ministral-8b-latest",
                "Ministral 8B",
                256_000,
                32_768,
                p(0.10, 0.10, 0.025),
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "phi",
        "Phi (Azure AI Foundry MaaS)",
        DialectId::OpenAi,
        "https://models.azure.com",
        AuthStyle::Custom("api-key"),
        "https://learn.microsoft.com/azure/ai-foundry/",
        true,
        false,
        &[m(
            "Phi-5",
            "Phi-5",
            128_000,
            16_384,
            p(0.10, 0.10, 0.025),
            false,
            true,
            false,
        )],
    ),
    prov(
        "custom",
        "Custom (OpenAI-compatible)",
        DialectId::OpenAi,
        "",
        AuthStyle::Bearer,
        "",
        false,
        false,
        &[],
    ),
    // ---------------- anthropic-dialect ----------------
    prov(
        "anthropic",
        "Anthropic",
        DialectId::Anthropic,
        "https://api.anthropic.com",
        AuthStyle::XApiKey,
        "https://docs.anthropic.com/en/api/messages",
        true,
        false,
        &[
            // Sonnet's 1M window needs a beta flag on the wire but the budget
            // is real; the old 200k substring table starved it.
            m(
                "claude-sonnet-5",
                "Claude Sonnet 5",
                1_000_000,
                64_000,
                p(3.00, 15.0, 0.30),
                true,
                true,
                true,
            ),
            m(
                "claude-opus-5",
                "Claude Opus 5",
                200_000,
                64_000,
                p(5.00, 25.0, 0.50),
                true,
                true,
                true,
            ),
            m(
                "claude-fable-5",
                "Claude Fable 5",
                200_000,
                64_000,
                p(1.00, 5.00, 0.10),
                true,
                true,
                true,
            ),
            m(
                "claude-haiku-4-5",
                "Claude Haiku 4.5",
                200_000,
                32_000,
                p(1.00, 5.00, 0.10),
                true,
                true,
                true,
            ),
            m(
                "claude-sonnet-4-5",
                "Claude Sonnet 4.5",
                200_000,
                64_000,
                p(3.00, 15.0, 0.30),
                true,
                true,
                true,
            ),
            m(
                "claude-opus-4-1",
                "Claude Opus 4.1",
                200_000,
                32_000,
                p(15.00, 75.0, 1.50),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "bedrock",
        "Amazon Bedrock",
        DialectId::Anthropic,
        "",
        AuthStyle::Bearer,
        "https://docs.aws.amazon.com/bedrock/latest/userguide/api-keys.html",
        true,
        false,
        &[
            m(
                "anthropic.claude-sonnet-5-v1:0",
                "Claude Sonnet 5 (Bedrock)",
                200_000,
                64_000,
                p(3.00, 15.0, 0.30),
                true,
                true,
                true,
            ),
            m(
                "anthropic.claude-haiku-4-5-v1:0",
                "Claude Haiku 4.5 (Bedrock)",
                200_000,
                32_000,
                p(1.00, 5.00, 0.10),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "vertex-anthropic",
        "Vertex AI (Anthropic)",
        DialectId::Anthropic,
        "https://us-east5-aiplatform.googleapis.com",
        AuthStyle::Bearer,
        "https://cloud.google.com/vertex-ai/generative-ai/docs/partner-models/use-claude",
        true,
        false,
        &[
            m(
                "claude-sonnet-5@20260501",
                "Claude Sonnet 5 (Vertex)",
                200_000,
                64_000,
                p(3.00, 15.0, 0.30),
                true,
                true,
                true,
            ),
            m(
                "claude-haiku-4-5@20251001",
                "Claude Haiku 4.5 (Vertex)",
                200_000,
                32_000,
                p(1.00, 5.00, 0.10),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "minimax",
        "minimax (Anthropic-compatible)",
        DialectId::Anthropic,
        "https://api.minimax.chat/anthropic",
        AuthStyle::XApiKey,
        "https://platform.minimax.io/docs/api-reference/text-anthropic-api",
        true,
        false,
        &[
            m(
                "minimax-m2",
                "minimax M2",
                204_800,
                32_768,
                p(0.30, 1.20, 0.03),
                true,
                true,
                false,
            ),
            m(
                "minimax-m2.1",
                "minimax M2.1",
                204_800,
                32_768,
                p(0.30, 1.20, 0.03),
                true,
                true,
                false,
            ),
        ],
    ),
    prov(
        "zai-coding",
        "Z.AI Coding Plan (Anthropic-compatible)",
        DialectId::Anthropic,
        "https://api.z.ai/api/anthropic",
        AuthStyle::XApiKey,
        "https://docs.z.ai/devpack/tool/claude",
        true,
        false,
        &[
            m(
                "glm-5.2",
                "GLM-5.2 (coding plan)",
                204_800,
                32_768,
                p(0.60, 2.20, 0.12),
                true,
                true,
                false,
            ),
            m(
                "glm-4.7-flashx",
                "GLM-4.7 FlashX (coding plan)",
                204_800,
                32_768,
                p(0.05, 0.20, 0.01),
                false,
                true,
                false,
            ),
        ],
    ),
    // ---------------- gemini-dialect ----------------
    prov(
        "gemini",
        "Google Gemini",
        DialectId::Gemini,
        "https://generativelanguage.googleapis.com",
        AuthStyle::Custom("x-goog-api-key"),
        "https://ai.google.dev/api/generate-content",
        true,
        false,
        &[
            m(
                "gemini-3.5-pro",
                "Gemini 3.5 Pro",
                1_048_576,
                65_536,
                p(1.25, 10.0, 0.3125),
                true,
                true,
                true,
            ),
            m(
                "gemini-3.5-flash",
                "Gemini 3.5 Flash",
                1_048_576,
                65_536,
                p(0.30, 2.50, 0.075),
                true,
                true,
                true,
            ),
            m(
                "gemini-3.5-flash-lite",
                "Gemini 3.5 Flash Lite",
                1_048_576,
                65_536,
                p(0.10, 0.40, 0.025),
                false,
                true,
                true,
            ),
            m(
                "gemini-2.5-pro",
                "Gemini 2.5 Pro",
                1_048_576,
                65_536,
                p(1.25, 10.0, 0.3125),
                true,
                true,
                true,
            ),
            m(
                "gemini-2.5-flash",
                "Gemini 2.5 Flash",
                1_048_576,
                65_536,
                p(0.30, 2.50, 0.075),
                true,
                true,
                true,
            ),
        ],
    ),
    prov(
        "vertex-gemini",
        "Vertex AI (Gemini)",
        DialectId::Gemini,
        "https://us-central1-aiplatform.googleapis.com",
        AuthStyle::Bearer,
        "https://cloud.google.com/vertex-ai/generative-ai/docs/model-reference/inference",
        true,
        false,
        &[
            m(
                "gemini-3.5-pro",
                "Gemini 3.5 Pro (Vertex)",
                1_048_576,
                65_536,
                p(1.25, 10.0, 0.3125),
                true,
                true,
                true,
            ),
            m(
                "gemini-3.5-flash",
                "Gemini 3.5 Flash (Vertex)",
                1_048_576,
                65_536,
                p(0.30, 2.50, 0.075),
                true,
                true,
                true,
            ),
        ],
    ),
    // ---------------- local (LocalDialect) ----------------
    prov(
        "ollama",
        "Ollama (local)",
        DialectId::Local,
        // Ollama's OpenAI-compatible surface is mounted under /v1.
        "http://localhost:11434/v1",
        AuthStyle::None,
        "https://github.com/ollama/ollama/blob/main/docs/openai.md",
        false,
        true,
        &[
            m(
                "qwen3-coder:30b",
                "Qwen3 Coder 30B",
                262_144,
                32_768,
                FREE,
                false,
                true,
                false,
            ),
            m(
                "qwen3:8b", "Qwen3 8B", 262_144, 32_768, FREE, false, true, false,
            ),
            m(
                "gpt-oss:120b",
                "gpt-oss 120B",
                131_072,
                32_768,
                FREE,
                true,
                true,
                false,
            ),
            m(
                "llama3.2-vision",
                "Llama 3.2 Vision",
                128_000,
                8_192,
                FREE,
                false,
                true,
                true,
            ),
        ],
    ),
    prov(
        "lmstudio",
        "LM Studio (local)",
        DialectId::Local,
        "http://localhost:1234",
        AuthStyle::None,
        "https://lmstudio.ai/docs/developer/openai-compat",
        false,
        true,
        &[
            m(
                "qwen2.5-coder-32b-instruct",
                "Qwen2.5 Coder 32B",
                32_768,
                8_192,
                FREE,
                false,
                true,
                false,
            ),
            m(
                "llama-3.3-70b-instruct",
                "Llama 3.3 70B",
                32_768,
                8_192,
                FREE,
                false,
                true,
                false,
            ),
        ],
    ),
    prov(
        "llamacpp",
        "llama.cpp server (local)",
        DialectId::Local,
        "http://localhost:8080",
        AuthStyle::None,
        "https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md",
        false,
        true,
        &[
            m(
                "qwen2.5-coder-14b",
                "Qwen2.5 Coder 14B GGUF",
                32_768,
                8_192,
                FREE,
                false,
                true,
                false,
            ),
            m(
                "gpt-oss-20b",
                "gpt-oss 20B GGUF",
                32_768,
                8_192,
                FREE,
                false,
                true,
                false,
            ),
        ],
    ),
];

/// Legacy / convenience ids that should resolve to a catalog provider.
/// The old `detect_provider` emitted `custom` and `phi`; both still resolve.
const ALIASES: &[(&str, &str)] = &[
    ("openai-compatible", "custom"),
    ("openai_compatible", "custom"),
    ("azure", "azure-openai"),
    ("google", "gemini"),
    ("google-gemini", "gemini"),
    ("x-ai", "grok"),
    ("xai", "grok"),
    ("moonshot", "kimi"),
    ("kimi-coding", "kimi-code"),
    ("kimi-for-coding", "kimi-code"),
    ("z-ai", "glm"),
    ("zai-coding-plan", "zai-coding"),
    ("z-ai-coding", "glm-coding"),
    ("glm-coding-plan", "glm-coding"),
    ("zhipu", "glm"),
    ("bigmodel", "glm"),
    ("command-code", "commandcode"),
    ("copilot", "github-copilot"),
    ("foundry", "phi"),
    ("lm-studio", "lmstudio"),
    ("llama.cpp", "llamacpp"),
    ("llama-cpp", "llamacpp"),
    ("claude", "anthropic"),
    ("openrouter.ai", "openrouter"),
    ("localhost", "ollama"),
];

pub fn providers() -> &'static [ProviderKind] {
    PROVIDERS
}

pub fn resolve_provider(id: &str) -> Option<ProviderKind> {
    let key = id.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    if let Some(p) = PROVIDERS.iter().find(|p| p.id == key) {
        return Some(*p);
    }
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == key)
        .and_then(|(_, target)| PROVIDERS.iter().find(|p| p.id == *target))
        .copied()
}

pub fn models_for(id: &str) -> &'static [ModelInfo] {
    resolve_provider(id).map(|p| p.models).unwrap_or(&[])
}

/// Every provider that serves `model`, in catalog order.
pub fn providers_for_model(model: &str) -> impl Iterator<Item = &'static ProviderKind> {
    let needle = model.trim().to_ascii_lowercase();
    PROVIDERS
        .iter()
        .filter(move |p| p.models.iter().any(|m| m.id.to_ascii_lowercase() == needle))
}

pub fn model_info(provider_id: &str, model: &str) -> Option<&'static ModelInfo> {
    let needle = model.trim().to_ascii_lowercase();
    resolve_provider(provider_id).and_then(|p| {
        p.models
            .iter()
            .find(|m| m.id.to_ascii_lowercase() == needle)
    })
}

/// Context window for a model id, in tokens.
///
/// Resolution order: exact id, then a model-id-qualified `provider/model`
/// match, then the longest catalog id that prefixes the string, then any
/// catalog id contained in it, then [`DEFAULT_CONTEXT_WINDOW`]. Exact-first
/// matters: `gemini-3.5-pro` and a hypothetical `gemini` both match, and the
/// shorter prefix must not win.
pub fn context_window_for(model: &str) -> u32 {
    find_model(model)
        .map(|(_, m)| m.context_window)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW)
}

pub fn max_output_for(model: &str) -> Option<u32> {
    find_model(model).map(|(_, m)| m.max_output)
}

/// Price table keyed by `"<provider>/<model>"` and, as a fallback, by the bare
/// model id (first catalog entry wins, which is deterministic).
fn price_index() -> &'static HashMap<String, Pricing> {
    static IDX: OnceLock<HashMap<String, Pricing>> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut map = HashMap::with_capacity(PROVIDERS.len() * 4);
        for provider in PROVIDERS {
            for model in provider.models {
                map.insert(format!("{}/{}", provider.id, model.id), model.pricing());
                map.entry(model.id.to_ascii_lowercase())
                    .or_insert_with(|| model.pricing());
            }
        }
        map
    })
}

/// USD per Mtok for a model. `None` means "not in the catalog" - callers must
/// treat that as unpriceable, never as free.
pub fn price_for(model: &str) -> Option<&'static Pricing> {
    let idx = price_index();
    let key = model.trim().to_ascii_lowercase();
    if let Some(p) = idx.get(&key) {
        return Some(p);
    }
    find_model(model).and_then(|(_, m)| idx.get(&m.id.to_ascii_lowercase()))
}

/// Look a model up across the whole catalog: exact id, then `provider/model`,
/// then longest-prefix, then substring.
pub fn find_model(model: &str) -> Option<(&'static ProviderKind, &'static ModelInfo)> {
    let raw = model.trim();
    let needle = raw.to_ascii_lowercase();

    // 1. exact model id
    for provider in PROVIDERS {
        if let Some(mi) = provider
            .models
            .iter()
            .find(|m| m.id.to_ascii_lowercase() == needle)
        {
            return Some((provider, mi));
        }
    }
    // 2. "provider/model"
    if let Some((prov, rest)) = raw.split_once('/') {
        if let Some(provider) = PROVIDERS
            .iter()
            .find(|p| p.id == prov.trim().to_ascii_lowercase())
        {
            if let Some(mi) = provider
                .models
                .iter()
                .find(|m| m.id.eq_ignore_ascii_case(rest))
            {
                return Some((provider, mi));
            }
        }
    }
    // 3. longest catalog id that is a prefix (handles dated / suffixed ids)
    let mut best: Option<(&'static ProviderKind, &'static ModelInfo)> = None;
    for provider in PROVIDERS {
        for mi in provider.models {
            let id = mi.id.to_ascii_lowercase();
            let underscored = id.replace(['-', '.'], "_");
            if needle.starts_with(&id) || needle.starts_with(&underscored) {
                let better = best.map(|(_, b)| id.len() > b.id.len()).unwrap_or(true);
                if better {
                    best = Some((provider, mi));
                }
            }
        }
    }
    if best.is_some() {
        return best;
    }
    // 4. any catalog id contained in the string
    for provider in PROVIDERS {
        for mi in provider.models {
            if needle.contains(&mi.id.to_ascii_lowercase()) {
                return Some((provider, mi));
            }
        }
    }
    None
}

/// Pick a provider id from an endpoint URL.
///
/// The old `detect_provider` (`swarm/llm.rs:349`) missed `openrouter` entirely
/// and folded `localhost`, `127.0.0.1`, `ollama` and `lmstudio` all into
/// `custom`, so a local model was invisible to every catalog lookup. Local
/// hosts are now resolved by their port as well as their name, because
/// `http://localhost:8080/v1/chat/completions` says nothing about which server
/// is listening.
pub fn detect_provider(url: &str) -> Option<&'static str> {
    let u = url.trim().to_ascii_lowercase();
    if u.is_empty() {
        return None;
    }
    let host = extract_host(&u);

    // Go lives under the same host as Zen but a different path; it must win
    // the host table below, which would otherwise resolve both to `opencode`.
    if u.contains("opencode.ai/zen/go") || u.contains("opencode.ai/inference/go") {
        return Some("opencode-go");
    }
    if u.contains("opencode.ai/zen") || u.contains("opencode.ai/inference") {
        return Some("opencode");
    }
    // Coding-plan subscriptions live on their own endpoints and must not be
    // folded into the pay-as-you-go provider for the same vendor.
    if u.contains("commandcode.ai") {
        return Some("commandcode");
    }
    if u.contains("api.kimi.com/coding") {
        return Some("kimi-code");
    }
    if u.contains("z.ai/api/coding") {
        return Some("glm-coding");
    }
    if u.contains("z.ai/api/anthropic") {
        return Some("zai-coding");
    }
    if u.contains("githubcopilot.com") {
        return Some("github-copilot");
    }

    // Local servers, by name and by well-known port.
    if u.contains("ollama") {
        return Some("ollama");
    }
    if u.contains("lmstudio") || u.contains("lm-studio") {
        return Some("lmstudio");
    }
    if u.contains("llama.cpp") || u.contains("llama-cpp") {
        return Some("llamacpp");
    }
    if is_loopback(&host) {
        return Some(local_by_port(&u));
    }
    if host == "localhost" {
        return Some(local_by_port(&u));
    }

    const HOSTS: &[(&str, &str)] = &[
        ("api.anthropic.com", "anthropic"),
        ("generativelanguage.googleapis.com", "gemini"),
        ("aiplatform.googleapis.com", "vertex-gemini"),
        ("bedrock-runtime", "bedrock"),
        ("api.deepseek.com", "deepseek"),
        ("api.x.ai", "grok"),
        ("api.moonshot.ai", "kimi"),
        ("api.z.ai", "glm"),
        ("api.minimax.chat", "minimax"),
        ("api.minimax.io", "minimax"),
        ("openrouter.ai", "openrouter"),
        ("integrate.api.nvidia.com", "nvidia"),
        ("api.together.xyz", "together"),
        ("api.fireworks.ai", "fireworks"),
        ("api.groq.com", "groq"),
        ("api.mistral.ai", "mistral"),
        ("api.opencode.ai", "opencode"),
        ("api.mimo.xiaomi.com", "mimo"),
        ("api.openai.com", "openai"),
        ("openai.azure.com", "azure-openai"),
        ("models.azure.com", "phi"),
    ];
    for (needle, id) in HOSTS {
        if host.contains(needle) {
            return Some(id);
        }
    }
    // Fall back to a path/name sniff, then to the OpenAI-compatible default -
    // which is the honest guess for an unknown host, since the dialect is a
    // guess the caller can always override with an explicit provider id.
    if u.contains("openrouter") {
        return Some("openrouter");
    }
    if u.contains("deepseek") {
        return Some("deepseek");
    }
    if u.contains("grok") || u.contains("x.ai") {
        return Some("grok");
    }
    if u.contains("moonshot") || u.contains("kimi") {
        return Some("kimi");
    }
    if u.contains("z.ai") || u.contains("bigmodel") {
        return Some("glm");
    }
    if u.contains("mimo") {
        return Some("mimo");
    }
    if u.contains("anthropic.com") {
        return Some("anthropic");
    }
    if u.contains("generativelanguage") || u.contains("googleapis") {
        return Some("gemini");
    }
    Some("openai")
}

fn extract_host(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .rsplit_once(':')
        .map(|(h, _)| h)
        .unwrap_or(rest)
        .to_string()
}

fn is_loopback(host: &str) -> bool {
    matches!(
        host,
        "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "::1"
    ) || host.starts_with("127.")
}

fn local_by_port(url: &str) -> &'static str {
    if url.contains(":11434") {
        "ollama"
    } else if url.contains(":1234") {
        "lmstudio"
    } else if url.contains(":8080") || url.contains(":5000") {
        "llamacpp"
    } else {
        "ollama"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_resolves() {
        for p in PROVIDERS {
            assert_eq!(
                resolve_provider(p.id).map(|r| r.id),
                Some(p.id),
                "provider {} does not resolve",
                p.id
            );
        }
        assert!(resolve_provider("nope-not-real").is_none());
        assert!(resolve_provider("").is_none());
    }

    #[test]
    fn provider_ids_are_unique() {
        let mut seen: Vec<&str> = PROVIDERS.iter().map(|p| p.id).collect();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "duplicate provider id in the catalog");
    }

    #[test]
    fn every_model_has_sane_shape() {
        for p in PROVIDERS {
            for m in p.models {
                assert!(
                    m.context_window > 0,
                    "{} {} has no context window",
                    p.id,
                    m.id
                );
                assert!(m.max_output > 0, "{} {} has no max output", p.id, m.id);
                assert!(
                    m.max_output <= m.context_window,
                    "{} {}: max_output {} exceeds context {}",
                    p.id,
                    m.id,
                    m.max_output,
                    m.context_window
                );
                assert!(!m.id.is_empty() && !m.label.is_empty());
            }
        }
    }

    #[test]
    fn pricing_is_sane() {
        for p in PROVIDERS {
            for m in p.models {
                assert!(
                    m.output_cost_per_mtok >= m.input_cost_per_mtok,
                    "{} {}: output {} cheaper than input {}",
                    p.id,
                    m.id,
                    m.output_cost_per_mtok,
                    m.input_cost_per_mtok
                );
                assert!(
                    m.cached_input_cost_per_mtok <= m.input_cost_per_mtok,
                    "{} {}: cached {} more expensive than input {}",
                    p.id,
                    m.id,
                    m.cached_input_cost_per_mtok,
                    m.input_cost_per_mtok
                );
                for (name, v) in [
                    ("input", m.input_cost_per_mtok),
                    ("output", m.output_cost_per_mtok),
                    ("cached", m.cached_input_cost_per_mtok),
                ] {
                    assert!(
                        v.is_finite() && v >= 0.0,
                        "{} {}: {} price is not a usable number ({v})",
                        p.id,
                        m.id,
                        name
                    );
                }
            }
        }
    }

    #[test]
    fn claude_sonnet_gets_its_real_context_window() {
        // The old substring table answered 200_000 for every "claude*".
        assert_eq!(context_window_for("claude-sonnet-5"), 1_000_000);
        assert_eq!(context_window_for("claude-opus-5"), 200_000);
        assert_eq!(context_window_for("claude-haiku-4-5"), 200_000);
    }

    #[test]
    fn deepseek_v41_flash_is_catalogued_as_vision_capable() {
        // DeepSeek V4.1-Flash is native multimodal; `deepseek-flash` is the
        // canonical id and `deepseek-v4-flash` is the compatibility alias that
        // routes to the same model. Both OpenCode Go and Command Code serve it
        // under their own ids.
        for (provider, model) in [
            ("deepseek", "deepseek-flash"),
            ("deepseek", "deepseek-v4-flash"),
            ("opencode-go", "deepseek-v4.1-flash"),
            ("commandcode", "deepseek/deepseek-v4.1-flash"),
        ] {
            let info = model_info(provider, model)
                .unwrap_or_else(|| panic!("{provider}/{model} missing from the catalog"));
            assert!(info.vision, "{provider}/{model} is native multimodal");
        }
        // The older V4 Pro is still text-only; it must not inherit V4.1's flag.
        assert!(!model_info("deepseek", "deepseek-v4-pro").unwrap().vision);
    }

    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn context_window_falls_back_documented_default() {
        assert_eq!(
            context_window_for("some-model-nobody-has-heard-of"),
            DEFAULT_CONTEXT_WINDOW
        );
        // The documented rationale: never larger than the old 200k guess, which
        // caused mid-turn 400s on real requests.
        assert!(DEFAULT_CONTEXT_WINDOW <= 200_000);
    }

    #[test]
    fn price_for_unknown_is_none_not_free() {
        assert!(price_for("totally-made-up-model").is_none());
        assert!(price_for("gpt-5.6-sol").is_some());
    }

    #[test]
    fn cached_input_actually_costs_less() {
        let p = price_for("claude-sonnet-5").unwrap();
        let full = p.cost_usd(100_000, 1_000, 0);
        let cached = p.cost_usd(100_000, 1_000, 90_000);
        assert!(
            cached < full * 0.5,
            "90% cache hit should be far cheaper: {cached} vs {full}"
        );
    }

    #[test]
    fn cost_clamps_cached_to_input() {
        let p = price_for("gpt-5.6-sol").unwrap();
        let a = p.cost_usd(100, 10, 100);
        let b = p.cost_usd(100, 10, 500);
        assert_eq!(
            a, b,
            "cached tokens above input must be clamped, not billed"
        );
    }

    #[test]
    fn detect_finds_every_vendor() {
        for (url, want) in [
            ("https://api.anthropic.com/v1/messages", "anthropic"),
            ("https://generativelanguage.googleapis.com", "gemini"),
            ("https://api.deepseek.com/chat/completions", "deepseek"),
            ("https://api.openai.com/v1/chat/completions", "openai"),
            (
                "https://openrouter.ai/api/v1/chat/completions",
                "openrouter",
            ),
            ("https://api.x.ai/v1/chat/completions", "grok"),
            ("https://api.moonshot.ai/v1/chat/completions", "kimi"),
            ("https://api.z.ai/api/paas/v4/chat/completions", "glm"),
            ("https://api.mimo.xiaomi.com/v1/chat/completions", "mimo"),
            (
                "https://MY-RESOURCE.openai.azure.com/openai",
                "azure-openai",
            ),
        ] {
            assert_eq!(detect_provider(url), Some(want), "wrong provider for {url}");
        }
    }

    #[test]
    fn detect_resolves_local_hosts() {
        for (url, want) in [
            ("http://localhost:11434/v1/chat/completions", "ollama"),
            ("http://127.0.0.1:11434/v1/chat/completions", "ollama"),
            ("http://localhost:1234/v1/chat/completions", "lmstudio"),
            ("http://localhost:8080/v1/chat/completions", "llamacpp"),
            ("http://localhost:9999/v1/chat/completions", "ollama"),
            ("http://0.0.0.0:8080/v1/chat/completions", "llamacpp"),
        ] {
            assert_eq!(
                detect_provider(url),
                Some(want),
                "local host {url} should not collapse to `custom`"
            );
        }
        // Loopback detection must beat the unknown-host fallback.
        assert_ne!(detect_provider("http://127.0.0.1:1234"), Some("openai"));
    }

    #[test]
    fn local_providers_are_first_class() {
        for id in ["ollama", "lmstudio", "llamacpp"] {
            let p = resolve_provider(id).unwrap_or_else(|| panic!("{id} missing"));
            assert_eq!(p.dialect, DialectId::Local);
            assert!(p.local, "{id} must be flagged local");
            assert!(!p.requires_key, "{id} must not require a key");
            assert_eq!(p.auth, AuthStyle::None);
            assert!(!p.models.is_empty(), "{id} should list models");
        }
    }

    #[test]
    fn every_provider_has_a_dialect_and_base_url_except_custom() {
        for p in PROVIDERS {
            if p.id == "custom" || p.id == "bedrock" {
                continue; // user-supplied base URL
            }
            assert!(
                p.base_url.starts_with("https://") || p.base_url.starts_with("http://"),
                "{} has an unusable base url: {:?}",
                p.id,
                p.base_url
            );
        }
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(
            resolve_provider("azure").map(|p| p.id),
            Some("azure-openai")
        );
        assert_eq!(resolve_provider("claude").map(|p| p.id), Some("anthropic"));
        assert_eq!(resolve_provider("OPENAI").map(|p| p.id), Some("openai"));
    }

    #[test]
    fn provider_qualified_lookup() {
        let mi = model_info("anthropic", "claude-sonnet-5").unwrap();
        assert_eq!(mi.context_window, 1_000_000);
        let (prov, mi) = find_model("opencode/claude-sonnet-4.5").unwrap();
        assert_eq!(prov.id, "opencode");
        assert_eq!(mi.id, "claude-sonnet-4.5");
    }

    #[test]
    fn find_model_prefers_the_longest_prefix() {
        let (_, m) = find_model("gemini-3.5-pro-001").unwrap();
        assert_eq!(m.id, "gemini-3.5-pro");
    }

    #[test]
    fn coding_plans_keep_their_own_endpoints_and_keys() {
        let kimi = resolve_provider("kimi").unwrap();
        let kimi_code = resolve_provider("kimi-code").unwrap();
        assert_ne!(kimi.base_url, kimi_code.base_url);
        assert_eq!(kimi_code.base_url, "https://api.kimi.com/coding/v1");

        let glm = resolve_provider("glm").unwrap();
        let glm_coding = resolve_provider("glm-coding").unwrap();
        assert_ne!(glm.base_url, glm_coding.base_url);
        assert_eq!(glm_coding.base_url, "https://api.z.ai/api/coding/paas/v4");

        assert_eq!(
            detect_provider("https://api.kimi.com/coding/v1/chat/completions"),
            Some("kimi-code")
        );
        assert_eq!(
            detect_provider("https://api.z.ai/api/coding/paas/v4/chat/completions"),
            Some("glm-coding")
        );
        assert_eq!(
            detect_provider("https://api.z.ai/api/paas/v4/chat/completions"),
            Some("glm")
        );
        assert_eq!(
            detect_provider("https://api.commandcode.ai/provider/v1/chat/completions"),
            Some("commandcode")
        );
        assert_eq!(
            detect_provider("https://api.githubcopilot.com/chat/completions"),
            Some("github-copilot")
        );
    }

    #[test]
    fn opencode_go_is_a_distinct_provider() {
        let p = resolve_provider("opencode-go").unwrap();
        assert_eq!(p.base_url, "https://opencode.ai/zen/go/v1");
        assert_eq!(p.auth, AuthStyle::Bearer);
        assert_eq!(
            detect_provider("https://opencode.ai/zen/go/v1/chat/completions"),
            Some("opencode-go")
        );
        // Zen and Go share a host but not a path.
        assert_eq!(
            detect_provider("https://api.opencode.ai/v1/chat/completions"),
            Some("opencode")
        );
        assert!(p.models.iter().any(|m| m.id == "kimi-k3"));
    }

    #[test]
    fn auth_styles_have_a_header_when_header_based() {
        assert_eq!(AuthStyle::Bearer.header(), Some("authorization"));
        assert_eq!(AuthStyle::XApiKey.header(), Some("x-api-key"));
        assert_eq!(AuthStyle::Custom("api-key").header(), Some("api-key"));
        assert_eq!(AuthStyle::None.header(), None);
        assert_eq!(AuthStyle::QueryKey.header(), None);
    }
}
