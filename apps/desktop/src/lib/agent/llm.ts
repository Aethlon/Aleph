import { useStore } from '../../store';
import { globalEventBus } from './stream/event-bus';
import type { ProviderConfig } from './types';
import { providerGetKey, providerIsUsable, providerList } from '../api/providers';

export const AGENT_ENDPOINT = (import.meta.env.VITE_TERMINAL_AGENT_ENDPOINT as string) || '';
export const AGENT_API_KEY = (import.meta.env.VITE_TERMINAL_AGENT_API_KEY as string) || '';
const AI_API_TIMEOUT = 45_000;

/** Providers whose wire format is OpenAI Chat Completions. */
const OPENAI_CHAT_PROVIDERS = new Set([
  'openai',
  'custom',
  'opencode',
  'commandcode',
  'kimi-code',
  'fireworks',
  'glm-coding',
  'github-copilot',
]);

const OPENAI_CHAT_DEFAULTS: Record<string, { base: string; model: string }> = {
  openai: { base: 'https://api.openai.com/v1/chat/completions', model: 'gpt-4o' },
  opencode: { base: 'https://api.opencode.ai/chat/completions', model: 'gpt-5.1-codex-mini' },
  commandcode: {
    base: 'https://api.commandcode.ai/provider/v1/chat/completions',
    model: 'deepseek/deepseek-v4.1-flash',
  },
  'kimi-code': {
    base: 'https://api.kimi.com/coding/v1/chat/completions',
    model: 'kimi-for-coding',
  },
  fireworks: {
    base: 'https://api.fireworks.ai/inference/v1/chat/completions',
    model: 'auto',
  },
  'glm-coding': {
    base: 'https://api.z.ai/api/coding/paas/v4/chat/completions',
    model: 'glm-5.3',
  },
  'github-copilot': {
    base: 'https://api.githubcopilot.com/chat/completions',
    model: 'gpt-4.1',
  },
};

function openAiChatBase(provider: string, customBaseUrl?: string): string {
  const base = customBaseUrl || OPENAI_CHAT_DEFAULTS[provider]?.base || OPENAI_CHAT_DEFAULTS.openai.base;
  return base.endsWith('/chat/completions') ? base : `${base.replace(/\/$/, '')}/chat/completions`;
}

function openAiChatModel(provider: string, customModel?: string): string {
  return customModel || OPENAI_CHAT_DEFAULTS[provider]?.model || 'gpt-4o';
}

function applyProviderHeaders(headers: Record<string, string>, provider: string) {
  if (provider !== 'github-copilot') return;
  headers['Openai-Intent'] = 'conversation-edits';
  headers['X-GitHub-Api-Version'] = '2026-08-01';
  headers['X-Interaction-Type'] = 'conversation-agent';
  headers['X-Interaction-Id'] = `haru-${Date.now()}`;
  headers['x-initiator'] = 'agent';
}

/** One prior turn of a chat request; matches `swarm_llm_turn`'s `history`.
 *  `content` stays `unknown` because several callers send a whole part object. */
export interface LlmHistoryTurn {
  role: string;
  content: unknown;
}

/** One parsed SSE `data:` chunk. The fields are the union of what the supported
 *  providers emit; anything a provider omits reads as `undefined`. */
interface SseChunk {
  choices?: Array<{
    delta?: SseDelta;
    finish_reason?: unknown;
  }>;
  usage?: {
    prompt_tokens?: number;
    completion_tokens?: number;
    total_tokens?: number;
    prompt_tokens_details?: { cached_tokens?: number };
    input_tokens?: number;
    output_tokens?: number;
  };
  type?: string;
  delta?: SseDelta;
  candidates?: Array<{ content?: { parts?: Array<{ text?: unknown }> } }>;
  usageMetadata?: {
    promptTokenCount?: number;
    candidatesTokenCount?: number;
    totalTokenCount?: number;
  };
}

interface SseDelta {
  content?: unknown;
  reasoning_content?: unknown;
  reasoning?: unknown;
  type?: string;
  text?: string;
  thinking?: string;
}

export async function fetchWithTimeout(url: string, options: RequestInit = {}, timeoutMs = AI_API_TIMEOUT): Promise<Response> {
  const controller = new AbortController();
  const timeoutId = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const resp = await fetch(url, { ...options, signal: options.signal || controller.signal });
    return resp;
  } finally {
    clearTimeout(timeoutId);
  }
}

// ─── Model cost per 1M tokens (input/output) ──────────────────────────────────
export function getModelCostPerToken(model: string): { input: number; output: number } {
  const m = model.toLowerCase();
  if (m.includes('gpt-4o-mini'))        return { input: 0.15,  output: 0.60 };
  if (m.includes('gpt-4o'))             return { input: 2.50,  output: 10.00 };
  if (m.includes('gpt-4-turbo'))        return { input: 10.00, output: 30.00 };
  if (m.includes('claude-3-5-sonnet'))  return { input: 3.00,  output: 15.00 };
  if (m.includes('claude-3-opus'))      return { input: 15.00, output: 75.00 };
  if (m.includes('claude-3-haiku'))     return { input: 0.25,  output: 1.25 };
  if (m.includes('deepseek-chat') || m.includes('deepseek-v3')) return { input: 0.14, output: 0.28 };
  if (m.includes('deepseek-reasoner') || m.includes('deepseek-r1')) return { input: 0.55, output: 2.19 };
  if (m.includes('gemini-1.5-pro'))    return { input: 1.25,  output: 5.00 };
  if (m.includes('gemini-1.5-flash'))  return { input: 0.075, output: 0.30 };
  if (m.includes('gemini-2.0'))        return { input: 0.10,  output: 0.40 };
  // Default
  return { input: 0.075, output: 0.27 };
}

export async function fetchBYOK(
  provider: string,
  apiKey: string,
  prompt: string,
  systemPrompt: string,
  history: LlmHistoryTurn[],
  customModel?: string,
  customBaseUrl?: string
): Promise<unknown> {
  const cleanKey = apiKey ? apiKey.trim() : '';
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
  };

  let url = '';
  let body: Record<string, unknown> = {};
  let model = '';

  if (OPENAI_CHAT_PROVIDERS.has(provider)) {
    model = openAiChatModel(provider, customModel);
    url = openAiChatBase(provider, customBaseUrl);
    if (cleanKey) headers['Authorization'] = `Bearer ${cleanKey}`;
    applyProviderHeaders(headers, provider);
    body = {
      model,
      // Not every coding-plan gateway accepts OpenAI's JSON response format.
      // The prompt asks for JSON regardless; only the long-standing OpenAI
      // path gets the hard mode switch.
      ...(provider === 'openai' || provider === 'opencode' || provider === 'custom'
        ? { response_format: { type: 'json_object' } }
        : {}),
      messages: [
        { role: 'system', content: systemPrompt },
        ...history.map(h => ({ role: h.role === 'user' ? 'user' : 'assistant', content: typeof h.content === 'string' ? h.content : JSON.stringify(h) })),
        { role: 'user', content: prompt }
      ]
    };
  } else if (provider === 'anthropic') {
    model = customModel || 'claude-3-5-sonnet-latest';
    url = customBaseUrl || 'https://api.anthropic.com/v1/messages';
    headers['x-api-key'] = cleanKey;
    headers['anthropic-version'] = '2023-06-01';
    body = {
      model,
      system: systemPrompt,
      max_tokens: 4000,
      messages: [
        ...history.map(h => ({ role: h.role === 'user' ? 'user' : 'assistant', content: typeof h.content === 'string' ? h.content : JSON.stringify(h) })),
        { role: 'user', content: prompt }
      ]
    };
  } else if (provider === 'deepseek') {
    model = customModel || 'deepseek-chat';
    if (model.includes('deepseek-v4') || (!model.includes('deepseek-chat') && !model.includes('deepseek-reasoner') && !model.includes('deepseek-coder') && !model.includes('deepseek-r1') && !model.includes('deepseek-v3'))) {
      model = 'deepseek-chat';
    }
    let base = customBaseUrl || 'https://api.deepseek.com/chat/completions';
    if (!base.endsWith('/chat/completions')) {
      base = base.endsWith('/v1') ? `${base}/chat/completions` : `${base.replace(/\/$/, '')}/chat/completions`;
    }
    url = base;
    headers['Authorization'] = `Bearer ${cleanKey}`;
    body = {
      model,
      response_format: { type: 'json_object' },
      messages: [
        { role: 'system', content: systemPrompt },
        ...history.map(h => ({ role: h.role === 'user' ? 'user' : 'assistant', content: typeof h.content === 'string' ? h.content : JSON.stringify(h) })),
        { role: 'user', content: prompt }
      ]
    };
  } else if (provider === 'gemini') {
    model = customModel || 'gemini-1.5-flash';
    const keyQuery = `?key=${cleanKey}`;
    url = customBaseUrl || `https://generativelanguage.googleapis.com/v1beta/models/${model}:generateContent${keyQuery}`;
    body = {
      contents: [
        { role: 'user', parts: [{ text: systemPrompt }] },
        ...history.map(h => ({
          role: h.role === 'user' ? 'user' : 'model',
          parts: [{ text: typeof h.content === 'string' ? h.content : JSON.stringify(h) }]
        })),
        { role: 'user', parts: [{ text: prompt }] }
      ],
      generationConfig: {
        responseMimeType: 'application/json'
      }
    };
  }

  const response = await fetchWithTimeout(url, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
    // A Copilot credential must never follow a redirect to another origin.
    redirect: provider === 'github-copilot' ? 'error' : 'follow',
  });

  if (!response.ok) {
    const errText = await response.text().catch(() => '');
    let detail = `HTTP ${response.status}`;
    try {
      const parsed = JSON.parse(errText);
      if (parsed.error?.message) {
        detail += `: ${parsed.error.message}`;
      } else if (parsed.message) {
        detail += `: ${parsed.message}`;
      }
    } catch {
      if (errText) detail += `: ${errText.slice(0, 150)}`;
    }
    throw new Error(`[${provider.toUpperCase()}] API request failed (${detail})`);
  }

  const resData = await response.json();
  let content = '';

  // Extract usage data from response
  let promptTokens = 0;
  let completionTokens = 0;
  let totalTokens = 0;
  let cachedTokens = 0;

  if (OPENAI_CHAT_PROVIDERS.has(provider) || provider === 'deepseek') {
    content = resData.choices?.[0]?.message?.content || '';
    promptTokens = resData.usage?.prompt_tokens || 0;
    completionTokens = resData.usage?.completion_tokens || 0;
    totalTokens = resData.usage?.total_tokens || 0;
    cachedTokens = resData.usage?.prompt_tokens_details?.cached_tokens || 0;
  } else if (provider === 'anthropic') {
    content = resData.content?.[0]?.text || '';
    promptTokens = resData.usage?.input_tokens || 0;
    completionTokens = resData.usage?.output_tokens || 0;
    totalTokens = promptTokens + completionTokens;
  } else if (provider === 'gemini') {
    content = resData.candidates?.[0]?.content?.parts?.[0]?.text || '';
    promptTokens = resData.usageMetadata?.promptTokenCount || 0;
    completionTokens = resData.usageMetadata?.candidatesTokenCount || 0;
    totalTokens = resData.usageMetadata?.totalTokenCount || 0;
  }

  // Emit usage to store
  if (totalTokens > 0) {
    const costPerToken = getModelCostPerToken(model);
    const cost = (promptTokens * costPerToken.input + completionTokens * costPerToken.output) / 1_000_000;
    useStore.getState().setContextUsage({
      promptTokens,
      completionTokens,
      totalTokens,
      cachedTokens,
      reasoningTokens: 0,
      cost,
      model,
      provider,
      timestamp: Date.now(),
    });
  }

  // Parse output to ensure it matches Haru schema
  try {
    return JSON.parse(content);
  } catch {
    // If provider did not return strict JSON, attempt to format it
    return {
      command: '',
      explanation: content,
      requires_confirmation: false
    };
  }
}

// ─── Auto-provider failover ───────────────────────────────────────────────────

/**
 * Every provider that has a usable key, read from the backend's encrypted
 * credential store.
 *
 * This replaces a `localStorage['haru-providers']` reader. Nothing in the app
 * ever wrote that key - the Settings wizard moved to the backend store and left
 * the reader behind - so the function it backed always returned `[]`. The
 * consequences were not obvious: the "recover the key from storage" branch never
 * fired, and the failover loop below always ran exactly one iteration, so
 * "auto-failover to another provider" could never actually fail over.
 *
 * The backend is now the single source of truth, which is also what makes the
 * persisted key unnecessary: nothing is read from disk to build this list.
 */
export async function effectiveProviders(): Promise<ProviderConfig[]> {
  let stored: Awaited<ReturnType<typeof providerList>>;
  try {
    stored = await providerList();
  } catch {
    return [];
  }
  const out: ProviderConfig[] = [];
  for (const p of stored) {
    if (!providerIsUsable(p)) continue;
    let key: string | null = null;
    try {
      key = await providerGetKey(p.provider);
    } catch {
      continue;
    }
    if (!key) continue;
    out.push({
      id: p.provider,
      name: p.provider,
      providerType: p.provider,
      baseUrl: p.base_url ?? '',
      apiKey: key,
      models: [],
      activeModel: p.model ?? '',
      connected: true,
      createdAt: 0,
    });
  }
  return out;
}

export function isRetryableError(err: unknown): boolean {
  const msg = String((err as { message?: unknown } | null | undefined)?.message || err || '').toLowerCase();
  // 401/403 = bad key — not retryable, surface immediately
  if (msg.includes('401') || msg.includes('403') || msg.includes('authentication') || msg.includes('unauthorized') || msg.includes('invalid') && msg.includes('key')) {
    return false;
  }
  if (msg.includes('high traffic') || msg.includes('econnreset') || msg.includes('enotfound') ||
      msg.includes('timeout') || msg.includes('aborted') || msg.includes('network') ||
      msg.includes('fetch') || msg.includes('500') || msg.includes('502') || msg.includes('503') ||
      msg.includes('529') || msg.includes('429')) {
    return true;
  }
  return false;
}

export async function fetchBYOKWithFailover(
  prompt: string,
  systemPrompt: string,
  history: LlmHistoryTurn[],
): Promise<unknown> {
  const profile = useStore.getState().profile;
  const config = useStore.getState().config;
  const addNotification = useStore.getState().addNotification;

  let currentApiKey = profile?.aiEditApiKey || '';
  let currentProvider = currentApiKey ? (profile?.aiEditApiProvider || 'openai') : '';

  // The one authoritative provider list. It used to be read twice from a
  // localStorage key nothing wrote, which made both the recovery branch below
  // and the fallback loop unreachable.
  const allProviders = (await effectiveProviders()).filter(p => p.connected && p.apiKey);

  if (!currentApiKey) {
    const primary = allProviders[0];
    if (primary) {
      currentApiKey = primary.apiKey;
      currentProvider = primary.providerType;
      useStore.getState().setProfile({ aiEditApiKey: primary.apiKey, aiEditApiProvider: primary.providerType });
    }
  }

  // No key anywhere — bail with a clear message
  if (!currentApiKey) {
    throw new Error('No API key configured. Open Settings → Providers and add your API key.');
  }

  // Build ordered provider list for failover: current key first, then the rest
  const currentIdx = allProviders.findIndex(p => p.providerType === currentProvider && p.apiKey === currentApiKey);

  const ordered: Array<{ providerType: string; apiKey: string; activeModel?: string; baseUrl?: string; name?: string }> =
    currentIdx >= 0
      ? [allProviders[currentIdx], ...allProviders.filter((_, i) => i !== currentIdx)]
      : [{ providerType: currentProvider, apiKey: currentApiKey, activeModel: config?.custom_model, baseUrl: config?.custom_base_url }, ...allProviders];

  let lastError: unknown = null;
  for (const prov of ordered) {
    try {
      const result = await fetchBYOK(
        prov.providerType, prov.apiKey, prompt, systemPrompt, history,
        prov.activeModel || config?.custom_model,
        prov.baseUrl || config?.custom_base_url,
      );
      // If we used a fallback provider, notify the user
      if (prov.providerType !== currentProvider || prov.apiKey !== currentApiKey) {
        addNotification(`Fallback to ${prov.name || prov.providerType} — primary provider unavailable`, 'info');
      }
      return result;
    } catch (err: unknown) {
      lastError = err;
      if (!isRetryableError(err)) {
        // Fatal error (bad key, invalid model, etc.) — don't try other providers
        throw err;
      }
      // Retryable error — try next provider
      continue;
    }
  }

  throw lastError || new Error('All configured providers are unavailable.');
}

// ─── Streaming BYOK ───────────────────────────────────────────────────────────
//
// These functions send the request with `stream: true` and parse the
// Server-Sent Events (SSE) response line-by-line, emitting `text_delta` and
// `reasoning_delta` events on the globalEventBus in real-time.
//
// The final accumulated text is returned as a resolved value so existing
// callers that await the full response still work without changes.

export interface StreamingCallbacks {
  onTextDelta?: (chunk: string) => void;
  onReasoningDelta?: (chunk: string) => void;
  onComplete?: (fullText: string) => void;
  signal?: AbortSignal;
}

/**
 * Build SSE request params for each provider (streaming variant).
 */
function buildStreamingRequest(
  provider: string,
  apiKey: string,
  prompt: string,
  systemPrompt: string,
  history: LlmHistoryTurn[],
  customModel?: string,
  customBaseUrl?: string,
): { url: string; headers: Record<string, string>; body: Record<string, unknown>; model: string } {
  const cleanKey = apiKey.trim();
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  let url = '';
  let body: Record<string, unknown> = {};
  let model = '';

  if (OPENAI_CHAT_PROVIDERS.has(provider)) {
    model = openAiChatModel(provider, customModel);
    url = openAiChatBase(provider, customBaseUrl);
    if (cleanKey) headers['Authorization'] = `Bearer ${cleanKey}`;
    applyProviderHeaders(headers, provider);
    body = {
      model,
      stream: true,
      // Include usage in the final streaming chunk (OpenAI feature)
      stream_options: { include_usage: true },
      // Cannot use json_object with stream — we'll parse free-form JSON from the accumulated text
      messages: [
        { role: 'system', content: systemPrompt },
        ...history.map(h => ({
          role: h.role === 'user' ? 'user' : 'assistant',
          content: typeof h.content === 'string' ? h.content : JSON.stringify(h),
        })),
        { role: 'user', content: prompt },
      ],
    };
  } else if (provider === 'anthropic') {
    model = customModel || 'claude-3-5-sonnet-latest';
    url = customBaseUrl || 'https://api.anthropic.com/v1/messages';
    headers['x-api-key'] = cleanKey;
    headers['anthropic-version'] = '2023-06-01';
    body = {
      model,
      stream: true,
      max_tokens: 8192,
      system: systemPrompt,
      messages: [
        ...history.map(h => ({
          role: h.role === 'user' ? 'user' : 'assistant',
          content: typeof h.content === 'string' ? h.content : JSON.stringify(h),
        })),
        { role: 'user', content: prompt },
      ],
    };
  } else if (provider === 'deepseek') {
    model = customModel || 'deepseek-chat';
    if (
      model.includes('deepseek-v4') ||
      (!model.includes('deepseek-chat') &&
        !model.includes('deepseek-reasoner') &&
        !model.includes('deepseek-coder') &&
        !model.includes('deepseek-r1') &&
        !model.includes('deepseek-v3'))
    ) {
      model = 'deepseek-chat';
    }
    let base = customBaseUrl || 'https://api.deepseek.com/chat/completions';
    if (!base.endsWith('/chat/completions')) {
      base = base.endsWith('/v1')
        ? `${base}/chat/completions`
        : `${base.replace(/\/$/, '')}/chat/completions`;
    }
    url = base;
    headers['Authorization'] = `Bearer ${cleanKey}`;
    body = {
      model,
      stream: true,
      messages: [
        { role: 'system', content: systemPrompt },
        ...history.map(h => ({
          role: h.role === 'user' ? 'user' : 'assistant',
          content: typeof h.content === 'string' ? h.content : JSON.stringify(h),
        })),
        { role: 'user', content: prompt },
      ],
    };
  } else if (provider === 'gemini') {
    model = customModel || 'gemini-2.0-flash';
    const keyQuery = `?key=${cleanKey}&alt=sse`;
    url =
      customBaseUrl ||
      `https://generativelanguage.googleapis.com/v1beta/models/${model}:streamGenerateContent${keyQuery}`;
    body = {
      contents: [
        { role: 'user', parts: [{ text: systemPrompt }] },
        ...history.map(h => ({
          role: h.role === 'user' ? 'user' : 'model',
          parts: [{ text: typeof h.content === 'string' ? h.content : JSON.stringify(h) }],
        })),
        { role: 'user', parts: [{ text: prompt }] },
      ],
    };
  }

  return { url, headers, body, model };
}

/**
 * Parse a single SSE `data:` line and return extracted text/reasoning content.
 */
function parseSseLine(
  provider: string,
  line: string,
): { text?: string; reasoning?: string; usage?: { promptTokens: number; completionTokens: number; totalTokens: number; cached?: number } } | null {
  const trimmed = line.trim();
  if (!trimmed.startsWith('data:')) return null;

  const data = trimmed.slice('data:'.length).trim();
  if (data === '[DONE]' || data === '') return null;

  let json: SseChunk;
  try {
    json = JSON.parse(data) as SseChunk;
  } catch {
    return null;
  }

  // ── OpenAI / DeepSeek / compatible ────────────────────────────────────
  if (json.choices) {
    const delta: SseDelta = json.choices[0]?.delta ?? {};
    const finishReason = json.choices[0]?.finish_reason;

    const result: ReturnType<typeof parseSseLine> = {};

    // Reasoning (DeepSeek-R1, o1)
    const reasoning = delta.reasoning_content ?? delta.reasoning;
    if (typeof reasoning === 'string' && reasoning.length > 0) {
      result.reasoning = reasoning;
    }

    // Regular content
    const content = delta.content;
    if (typeof content === 'string' && content.length > 0) {
      result.text = content;
    }

    // Usage (appears in the final chunk when stream_options.include_usage=true)
    if (json.usage) {
      result.usage = {
        promptTokens: json.usage.prompt_tokens ?? 0,
        completionTokens: json.usage.completion_tokens ?? 0,
        totalTokens: json.usage.total_tokens ?? 0,
        cached: json.usage.prompt_tokens_details?.cached_tokens ?? 0,
      };
    }

    if (result.text || result.reasoning || result.usage) return result;
    if (finishReason) return {}; // stop signal, no content
    return null;
  }

  // ── Anthropic ─────────────────────────────────────────────────────────
  if (provider === 'anthropic') {
    const type = json.type;
    if (type === 'content_block_delta') {
      const delta: SseDelta = json.delta ?? {};
      if (delta.type === 'text_delta') return { text: delta.text ?? '' };
      if (delta.type === 'thinking_delta') return { reasoning: delta.thinking ?? '' };
    }
    if (type === 'message_delta' && json.usage) {
      return {
        usage: {
          promptTokens: 0,
          completionTokens: json.usage.output_tokens ?? 0,
          totalTokens: json.usage.output_tokens ?? 0,
        },
      };
    }
    return null;
  }

  // ── Gemini ────────────────────────────────────────────────────────────
  if (provider === 'gemini') {
    const parts = json.candidates?.[0]?.content?.parts ?? [];
    let combined = '';
    for (const part of parts) {
      if (typeof part.text === 'string') combined += part.text;
    }
    const usageMeta = json.usageMetadata;
    const result: ReturnType<typeof parseSseLine> = {};
    if (combined) result.text = combined;
    if (usageMeta) {
      result.usage = {
        promptTokens: usageMeta.promptTokenCount ?? 0,
        completionTokens: usageMeta.candidatesTokenCount ?? 0,
        totalTokens: usageMeta.totalTokenCount ?? 0,
      };
    }
    if (result.text || result.usage) return result;
    return null;
  }

  return null;
}

/**
 * Streaming BYOK fetch — returns a promise that resolves to the fully
 * accumulated text (for use by existing non-streaming callers), while also
 * emitting `text_delta` / `reasoning_delta` events to the globalEventBus for
 * real-time UI updates.
 *
 * The accumulated full text is NOT parsed as JSON here — the caller is
 * responsible for parsing it, as the streaming response comes as plain text.
 */
export async function fetchBYOKStreaming(
  provider: string,
  apiKey: string,
  prompt: string,
  systemPrompt: string,
  history: LlmHistoryTurn[],
  customModel?: string,
  customBaseUrl?: string,
  callbacks: StreamingCallbacks = {},
): Promise<string> {
  const { url, headers, body, model } = buildStreamingRequest(
    provider, apiKey, prompt, systemPrompt, history, customModel, customBaseUrl,
  );

  if (!url) {
    throw new Error(`Streaming not supported for provider: ${provider}`);
  }

  const controller = new AbortController();
  if (callbacks.signal) {
    callbacks.signal.addEventListener('abort', () => controller.abort());
  }
  // 3-minute hard timeout for streaming responses
  const timeoutId = setTimeout(() => controller.abort(), 180_000);

  let response: Response;
  try {
    response = await fetch(url, {
      method: 'POST',
      headers,
      body: JSON.stringify(body),
      signal: controller.signal,
      redirect: provider === 'github-copilot' ? 'error' : 'follow',
    });
  } finally {
    clearTimeout(timeoutId);
  }

  if (!response.ok) {
    const errText = await response.text().catch(() => '');
    let detail = `HTTP ${response.status}`;
    try {
      const parsed = JSON.parse(errText);
      if (parsed.error?.message) detail += `: ${parsed.error.message}`;
      else if (parsed.message) detail += `: ${parsed.message}`;
    } catch {
      if (errText) detail += `: ${errText.slice(0, 150)}`;
    }
    throw new Error(`[${provider.toUpperCase()}] Streaming request failed (${detail})`);
  }

  const reader = response.body?.getReader();
  if (!reader) throw new Error('Response body is not readable');

  const decoder = new TextDecoder();
  let lineBuffer = '';
  let fullText = '';
  let fullReasoning = '';
  let lastUsage: { promptTokens: number; completionTokens: number; totalTokens: number; cached?: number } | undefined;

  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;

      lineBuffer += decoder.decode(value, { stream: true });

      // Process complete lines (SSE lines end with \n)
      const lines = lineBuffer.split('\n');
      // Keep the last (potentially incomplete) chunk in the buffer
      lineBuffer = lines.pop() ?? '';

      for (const line of lines) {
        const parsed = parseSseLine(provider, line);
        if (!parsed) continue;

        if (parsed.text) {
          fullText += parsed.text;
          callbacks.onTextDelta?.(parsed.text);
          // Emit to globalEventBus so SessionProcessor / useStreamingMessage pick it up
          globalEventBus.emit('agent-stream:text_delta', { type: 'text_delta', content: parsed.text });
        }

        if (parsed.reasoning) {
          fullReasoning += parsed.reasoning;
          callbacks.onReasoningDelta?.(parsed.reasoning);
          globalEventBus.emit('agent-stream:reasoning_delta', { type: 'reasoning_delta', content: parsed.reasoning });
        }

        if (parsed.usage) {
          lastUsage = parsed.usage;
        }
      }
    }
  } finally {
    reader.releaseLock();
  }

  // Emit usage to store
  if (lastUsage && (lastUsage.totalTokens > 0 || lastUsage.completionTokens > 0)) {
    const costPerToken = getModelCostPerToken(model);
    const cost =
      (lastUsage.promptTokens * costPerToken.input +
        lastUsage.completionTokens * costPerToken.output) /
      1_000_000;
    useStore.getState().setContextUsage({
      promptTokens: lastUsage.promptTokens,
      completionTokens: lastUsage.completionTokens,
      totalTokens: lastUsage.totalTokens,
      cachedTokens: lastUsage.cached ?? 0,
      reasoningTokens: 0,
      cost,
      model,
      provider,
      timestamp: Date.now(),
    });
  }

  const combined = fullReasoning ? `<think>${fullReasoning}</think>\n${fullText}` : fullText;
  callbacks.onComplete?.(combined);
  return fullText;
}

/**
 * Streaming version of fetchBYOKWithFailover.
 *
 * Tries each configured provider in order, falls back on retryable errors.
 * Emits text_delta events on the globalEventBus as they arrive.
 * Returns the accumulated full text string (NOT parsed JSON).
 */
export async function fetchBYOKStreamingWithFailover(
  prompt: string,
  systemPrompt: string,
  history: LlmHistoryTurn[],
  callbacks: StreamingCallbacks = {},
): Promise<string> {
  const profile = useStore.getState().profile;
  const config = useStore.getState().config;
  const addNotification = useStore.getState().addNotification;

  let currentApiKey = profile?.aiEditApiKey || '';
  let currentProvider = currentApiKey ? (profile?.aiEditApiProvider || 'openai') : '';

  // One provider list, from the backend store. See `effectiveProviders` for why
  // this is no longer read from localStorage.
  const allProviders = (await effectiveProviders()).filter(p => p.connected && p.apiKey);

  if (!currentApiKey) {
    const primary = allProviders[0];
    if (primary) {
      currentApiKey = primary.apiKey;
      currentProvider = primary.providerType;
      useStore.getState().setProfile({ aiEditApiKey: primary.apiKey, aiEditApiProvider: primary.providerType });
    }
  }

  if (!currentApiKey) {
    throw new Error('No API key configured. Open Settings → Providers and add your API key.');
  }

  const currentIdx = allProviders.findIndex(
    p => p.providerType === currentProvider && p.apiKey === currentApiKey,
  );
  const ordered: Array<{
    providerType: string;
    apiKey: string;
    activeModel?: string;
    baseUrl?: string;
    name?: string;
  }> =
    currentIdx >= 0
      ? [allProviders[currentIdx], ...allProviders.filter((_, i) => i !== currentIdx)]
      : [
          {
            providerType: currentProvider,
            apiKey: currentApiKey,
            activeModel: config?.custom_model,
            baseUrl: config?.custom_base_url,
          },
          ...allProviders,
        ];

  let lastError: unknown = null;
  for (const prov of ordered) {
    try {
      const result = await fetchBYOKStreaming(
        prov.providerType,
        prov.apiKey,
        prompt,
        systemPrompt,
        history,
        prov.activeModel || config?.custom_model,
        prov.baseUrl || config?.custom_base_url,
        callbacks,
      );
      if (prov.providerType !== currentProvider || prov.apiKey !== currentApiKey) {
        addNotification(
          `Fallback to ${prov.name || prov.providerType} — primary provider unavailable`,
          'info',
        );
      }
      return result;
    } catch (err: unknown) {
      lastError = err;
      if (!isRetryableError(err)) throw err;
      continue;
    }
  }

  throw lastError || new Error('All configured providers are unavailable.');
}
