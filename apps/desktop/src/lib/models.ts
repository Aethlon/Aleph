export interface ModelInfo {
  id: string;
  name: string;
  provider: string;
  contextWindow?: number;
  maxOutput?: number;
}

export const MODEL_CATALOG: ModelInfo[] = [
  // OpenAI
  { id: 'gpt-4o', name: 'GPT-4o', provider: 'openai', contextWindow: 128_000, maxOutput: 16_384 },
  { id: 'gpt-4o-mini', name: 'GPT-4o Mini', provider: 'openai', contextWindow: 128_000, maxOutput: 16_384 },
  { id: 'gpt-4-turbo', name: 'GPT-4 Turbo', provider: 'openai', contextWindow: 128_000, maxOutput: 4_096 },
  { id: 'gpt-4.1', name: 'GPT-4.1', provider: 'openai', contextWindow: 1_048_576, maxOutput: 32_768 },
  { id: 'gpt-4.1-mini', name: 'GPT-4.1 Mini', provider: 'openai', contextWindow: 1_048_576, maxOutput: 32_768 },
  { id: 'gpt-4.1-nano', name: 'GPT-4.1 Nano', provider: 'openai', contextWindow: 1_048_576, maxOutput: 32_768 },
  { id: 'o3', name: 'o3', provider: 'openai', contextWindow: 200_000, maxOutput: 100_000 },
  { id: 'o3-mini', name: 'o3-mini', provider: 'openai', contextWindow: 200_000, maxOutput: 100_000 },
  { id: 'o4-mini', name: 'o4-mini', provider: 'openai', contextWindow: 200_000, maxOutput: 100_000 },
  { id: 'codex-mini', name: 'codex-mini', provider: 'openai', contextWindow: 200_000, maxOutput: 100_000 },

  // Anthropic
  { id: 'claude-sonnet-4-20250514', name: 'Claude Sonnet 4', provider: 'anthropic', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'claude-3-5-sonnet-20241022', name: 'Claude 3.5 Sonnet', provider: 'anthropic', contextWindow: 200_000, maxOutput: 8_192 },
  { id: 'claude-3-5-haiku-20241022', name: 'Claude 3.5 Haiku', provider: 'anthropic', contextWindow: 200_000, maxOutput: 8_192 },
  { id: 'claude-3-opus-20240229', name: 'Claude 3 Opus', provider: 'anthropic', contextWindow: 200_000, maxOutput: 4_096 },
  { id: 'claude-3-haiku-20240307', name: 'Claude 3 Haiku', provider: 'anthropic', contextWindow: 200_000, maxOutput: 4_096 },
  { id: 'claude-3-5-sonnet-latest', name: 'Claude 3.5 Sonnet', provider: 'anthropic', contextWindow: 200_000, maxOutput: 8_192 },

  // DeepSeek
  { id: 'deepseek-chat', name: 'DeepSeek Chat (V3)', provider: 'deepseek', contextWindow: 128_000, maxOutput: 8_192 },
  { id: 'deepseek-reasoner', name: 'DeepSeek Reasoner (R1)', provider: 'deepseek', contextWindow: 128_000, maxOutput: 8_192 },
  { id: 'deepseek-coder', name: 'DeepSeek Coder', provider: 'deepseek', contextWindow: 128_000, maxOutput: 8_192 },
  { id: 'deepseek-r1', name: 'DeepSeek R1', provider: 'deepseek', contextWindow: 128_000, maxOutput: 16_384 },
  { id: 'deepseek-v3', name: 'DeepSeek V3', provider: 'deepseek', contextWindow: 128_000, maxOutput: 16_384 },

  // OpenCode Zen (pay-as-you-go) and Go (subscription, separate endpoint)
  { id: 'gpt-5.1-codex', name: 'Codex 5.1', provider: 'opencode', contextWindow: 300_000, maxOutput: 100_000 },
  { id: 'gpt-5.1-codex-mini', name: 'Codex 5.1 Mini', provider: 'opencode', contextWindow: 300_000, maxOutput: 100_000 },
  { id: 'gpt-5.1-codex-max', name: 'Codex 5.1 Max', provider: 'opencode', contextWindow: 300_000, maxOutput: 100_000 },
  { id: 'claude-sonnet-4.5', name: 'Claude Sonnet 4.5', provider: 'opencode', contextWindow: 300_000, maxOutput: 64_000 },
  { id: 'claude-opus-4.1', name: 'Claude Opus 4.1', provider: 'opencode', contextWindow: 300_000, maxOutput: 64_000 },
  { id: 'deepseek-r1-0528', name: 'DeepSeek R1 (0528)', provider: 'opencode', contextWindow: 128_000, maxOutput: 32_000 },
  { id: 'qwen3-coder:480b', name: 'Qwen3 Coder 480B', provider: 'opencode', contextWindow: 128_000, maxOutput: 32_000 },

  // OpenCode Go subscription catalog (live /models is authoritative).
  { id: 'kimi-k3', name: 'Kimi K3', provider: 'opencode-go', contextWindow: 256_000, maxOutput: 64_000 },
  { id: 'glm-5.3', name: 'GLM-5.3', provider: 'opencode-go', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'glm-5.3-flash', name: 'GLM-5.3 Flash', provider: 'opencode-go', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'glm-5.2', name: 'GLM-5.2', provider: 'opencode-go', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'deepseek-v4-pro', name: 'DeepSeek V4 Pro', provider: 'opencode-go', contextWindow: 163_840, maxOutput: 32_768 },
  { id: 'qwen3.8-max', name: 'Qwen3.8 Max', provider: 'opencode-go', contextWindow: 256_000, maxOutput: 65_536 },
  { id: 'minimax-m3', name: 'MiniMax M3', provider: 'opencode-go', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'gpt-6-luna', name: 'GPT-6 Luna', provider: 'opencode-go', contextWindow: 400_000, maxOutput: 128_000 },
  { id: 'gpt-5.6-luna', name: 'GPT-5.6 Luna', provider: 'opencode-go', contextWindow: 400_000, maxOutput: 128_000 },
  { id: 'claude-haiku-5.5', name: 'Claude Haiku 5.5', provider: 'opencode-go', contextWindow: 200_000, maxOutput: 64_000 },
  { id: 'grok-4.7', name: 'Grok 4.7', provider: 'opencode-go', contextWindow: 256_000, maxOutput: 64_000 },

  // Coding-plan subscriptions (separate endpoints and keys from the vendor APIs)
  { id: 'kimi-for-coding', name: 'Kimi for Coding', provider: 'kimi-code', contextWindow: 262_144, maxOutput: 32_768 },
  { id: 'kimi-for-coding-highspeed', name: 'Kimi for Coding Highspeed', provider: 'kimi-code', contextWindow: 262_144, maxOutput: 32_768 },
  { id: 'kimi-k2.7-code', name: 'Kimi K2.7 Code', provider: 'kimi-code', contextWindow: 262_144, maxOutput: 32_768 },
  { id: 'glm-5.3', name: 'GLM-5.3', provider: 'glm-coding', contextWindow: 204_800, maxOutput: 32_768 },
  { id: 'glm-5.3-flash', name: 'GLM-5.3 Flash', provider: 'glm-coding', contextWindow: 204_800, maxOutput: 32_768 },
  { id: 'deepseek/deepseek-v4.1-flash', name: 'DeepSeek V4.1 Flash', provider: 'commandcode', contextWindow: 1_000_000, maxOutput: 64_000 },
  { id: 'kimi-k3', name: 'Kimi K3', provider: 'commandcode', contextWindow: 256_000, maxOutput: 64_000 },
  { id: 'auto', name: 'Nexus Auto', provider: 'fireworks', contextWindow: 128_000, maxOutput: 16_384 },
  { id: 'deepseek-v4p1-flash-1017-ultrafast', name: 'DeepSeek V4.1 Flash (Nexus Ultrafast)', provider: 'fireworks' },
  { id: 'gpt-4.1', name: 'GPT-4.1 (Copilot)', provider: 'github-copilot', contextWindow: 128_000, maxOutput: 16_384 },
  { id: 'gpt-4o', name: 'GPT-4o (Copilot)', provider: 'github-copilot', contextWindow: 128_000, maxOutput: 16_384 },

  // Google
  { id: 'gemini-2.5-pro', name: 'Gemini 2.5 Pro', provider: 'gemini', contextWindow: 1_048_576, maxOutput: 65_536 },
  { id: 'gemini-2.5-flash', name: 'Gemini 2.5 Flash', provider: 'gemini', contextWindow: 1_048_576, maxOutput: 65_536 },
  { id: 'gemini-2.0-flash', name: 'Gemini 2.0 Flash', provider: 'gemini', contextWindow: 1_048_576, maxOutput: 8_192 },
  { id: 'gemini-1.5-pro', name: 'Gemini 1.5 Pro', provider: 'gemini', contextWindow: 2_097_152, maxOutput: 8_192 },
  { id: 'gemini-1.5-flash', name: 'Gemini 1.5 Flash', provider: 'gemini', contextWindow: 1_048_576, maxOutput: 8_192 },
];

/**
 * Display labels for the variant suffixes a provider appends to a model id
 * (`glm-5.3-flash`, `gpt-5.1-codex-max`). Display only: routing always uses the
 * full id.
 */
export const MODEL_VARIANT_LABELS: Record<string, string> = {
  max: 'Max',
  mini: 'Mini',
  ultrafast: 'Ultrafast',
  flash: 'Fast',
  highspeed: 'Fast',
  pro: 'Pro',
  lite: 'Lite',
  nano: 'Nano',
  air: 'Air',
};

export function modelVariantLabel(suffix: string): string {
  return MODEL_VARIANT_LABELS[suffix] ?? suffix.charAt(0).toUpperCase() + suffix.slice(1);
}

export interface ProviderConfig {
  ai_provider?: string;
  openai_api_key?: string;
  anthropic_api_key?: string;
  deepseek_api_key?: string;
  gemini_api_key?: string;
  custom_model?: string;
  custom_base_url?: string;
}

export function getActiveProviders(config: ProviderConfig): string[] {
  const active: string[] = [];
  if (config.openai_api_key?.trim()) active.push('openai');
  if (config.anthropic_api_key?.trim()) active.push('anthropic');
  if (config.deepseek_api_key?.trim()) active.push('deepseek');
  if (config.gemini_api_key?.trim()) active.push('gemini');
  if (config.custom_base_url?.trim() || config.custom_model?.trim()) active.push('custom');
  return active;
}

export function getAvailableModels(config: ProviderConfig): ModelInfo[] {
  const activeProviders = getActiveProviders(config);
  
  // If custom model or endpoint is set, include a dynamic Custom Model entry
  const available: ModelInfo[] = [];

  if (config.custom_model?.trim()) {
    available.push({
      id: config.custom_model.trim(),
      name: `Custom (${config.custom_model.trim()})`,
      provider: 'custom',
      contextWindow: 128_000,
      maxOutput: 16_384,
    });
  }

  // Filter catalog to ONLY models belonging to active/configured providers
  if (activeProviders.length > 0) {
    const catalogMatches = MODEL_CATALOG.filter(m => activeProviders.includes(m.provider));
    available.push(...catalogMatches);
  }

  // If no providers configured yet, return default catalog so user can see available options
  if (available.length === 0) {
    return MODEL_CATALOG;
  }

  return available;
}

export function resolveModelId(provider: string, customModel?: string): string {
  if (customModel) return customModel.toLowerCase();
  const fallback: Record<string, string> = {
    openai: 'gpt-4o',
    anthropic: 'claude-3-5-sonnet-latest',
    deepseek: 'deepseek-chat',
    gemini: 'gemini-2.0-flash',
    opencode: 'gpt-5.1-codex-mini',
    'opencode-go': 'kimi-k3',
    'kimi-code': 'kimi-for-coding',
    'glm-coding': 'glm-5.3',
    commandcode: 'deepseek/deepseek-v4.1-flash',
    fireworks: 'auto',
    'github-copilot': 'gpt-4.1',
  };
  return fallback[provider] ?? 'deepseek-chat';
}

export function getModelInfo(provider: string, customModel?: string): ModelInfo {
  const id = resolveModelId(provider, customModel);
  const found = MODEL_CATALOG.find(m => m.id === id || m.id.includes(id) || id.includes(m.id));
  if (found) return found;
  const lowerName = id.toLowerCase();
  if (lowerName.includes('gemini')) return { id, name: id, provider: 'gemini', contextWindow: 1_048_576, maxOutput: 65_536 };
  if (lowerName.includes('claude')) return { id, name: id, provider: 'anthropic', contextWindow: 200_000, maxOutput: 64_000 };
  if (lowerName.includes('deepseek')) return { id, name: id, provider: 'deepseek', contextWindow: 64_000, maxOutput: 8_192 };
  if (lowerName.includes('gpt') || lowerName.includes('o3') || lowerName.includes('o4')) return { id, name: id, provider: 'openai', contextWindow: 128_000, maxOutput: 16_384 };
  return { id, name: id, provider, contextWindow: 128_000, maxOutput: 16_384 };
}
