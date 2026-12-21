import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { ProviderMark } from '../ProviderMark';
import {
  FALLBACK_PROVIDER_GLYPH_KEY,
  HARU_PROVIDER_OPTIONS,
  PROVIDER_GLYPH_KEYS,
  PROVIDER_GLYPHS,
  ProviderGlyph,
  haruProviderOption,
  hasProviderGlyph,
  normalizeProviderId,
  providerGlyphKey,
  resolveHaruProviderId,
} from '../providerGlyphs';

describe('Kumi provider glyph coverage', () => {
  it('ships the 40 upstream provider marks plus the OpenCode mark', () => {
    expect(PROVIDER_GLYPH_KEYS).toHaveLength(41);
    for (const key of [
      'anthropic',
      'openai',
      'google',
      'xai',
      'mistral',
      'deepseek',
      'meta',
      'cohere',
      'groq',
      'perplexity',
      'qwen',
      'microsoft',
      'amazon',
      'nvidia',
      'moonshot',
      'minimax',
      'ollama',
      'openrouter',
      'together',
      'fireworks',
    ]) {
      expect(PROVIDER_GLYPH_KEYS).toContain(key);
    }
  });

  it('every mark carries drawable shapes', () => {
    for (const [key, def] of Object.entries(PROVIDER_GLYPHS)) {
      expect(def.shapes.length, key).toBeGreaterThan(0);
      for (const [tag, attrs] of def.shapes) {
        if (tag === 'path') {
          expect(String(attrs.d ?? '').length, `${key} path`).toBeGreaterThan(0);
        } else {
          expect(Number(attrs.r ?? 0), `${key} circle`).toBeGreaterThan(0);
        }
      }
    }
  });

  it('resolves HARU ids and aliases to the right Kumi mark', () => {
    expect(providerGlyphKey('anthropic')).toBe('anthropic');
    expect(providerGlyphKey('gemini')).toBe('google');
    expect(providerGlyphKey('google')).toBe('google');
    expect(providerGlyphKey('grok')).toBe('xai');
    expect(providerGlyphKey('xai')).toBe('xai');
    expect(providerGlyphKey('kimi')).toBe('moonshot');
    expect(providerGlyphKey('kimi-code')).toBe('moonshot');
    expect(providerGlyphKey('fireworks')).toBe('fireworks');
    expect(providerGlyphKey('azure-openai')).toBe('microsoft');
    expect(providerGlyphKey('bedrock')).toBe('amazon');
    expect(providerGlyphKey('vertex-gemini')).toBe('google');
    expect(providerGlyphKey('vertex-anthropic')).toBe('anthropic');
    expect(providerGlyphKey('custom')).toBe('custom');
    expect(providerGlyphKey(' Anthropic ')).toBe('anthropic');
    expect(providerGlyphKey('OPENAI')).toBe('openai');
    expect(normalizeProviderId(' OpenAI_Code ')).toBe('openai-code');
  });

  it('falls back for providers without a Kumi mark and unknown ids', () => {
    for (const id of ['glm', 'zai-coding', 'commandcode', 'github-copilot', 'mimo', 'lmstudio', 'nope-not-real', '']) {
      expect(providerGlyphKey(id), id).toBeNull();
      expect(hasProviderGlyph(id), id).toBe(false);
    }
    expect(hasProviderGlyph('anthropic')).toBe(true);
    expect(hasProviderGlyph('gemini')).toBe(true);
    expect(providerGlyphKey('opencode')).toBe('opencode');
    expect(providerGlyphKey('opencode-go')).toBe('opencode');
    expect(hasProviderGlyph('opencode')).toBe(true);
  });

  it('lists every HARU catalog provider exactly once', () => {
    const ids = HARU_PROVIDER_OPTIONS.map((option) => option.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const id of ['openai', 'anthropic', 'gemini', 'grok', 'deepseek', 'opencode', 'opencode-go', 'custom', 'ollama']) {
      expect(ids).toContain(id);
    }
    for (const option of HARU_PROVIDER_OPTIONS) {
      expect(resolveHaruProviderId(option.id)).toBe(option.id);
      expect(haruProviderOption(option.id)).toBe(option);
      expect(option.modelPlaceholder.trim()).not.toBe('');
    }
  });

  it('resolves alias ids to HARU catalog options', () => {
    expect(resolveHaruProviderId('google')).toBe('gemini');
    expect(resolveHaruProviderId('xai')).toBe('grok');
    expect(resolveHaruProviderId('azure')).toBe('azure-openai');
    expect(haruProviderOption('google')?.id).toBe('gemini');
    expect(haruProviderOption('xai')?.id).toBe('grok');
    expect(haruProviderOption('nope')).toBeUndefined();
  });
});

describe('ProviderGlyph rendering', () => {
  it('renders the resolved glyph at the requested size', () => {
    const { container } = render(<ProviderGlyph provider="gemini" size={20} />);
    const svg = container.querySelector('svg');
    expect(svg).toHaveAttribute('data-provider-glyph', 'google');
    expect(svg).toHaveAttribute('viewBox', '0 0 24 24');
    expect(svg).toHaveAttribute('width', '20');
    expect(svg?.querySelector('path')).not.toBeNull();
  });

  it('renders the neutral fallback for unknown providers', () => {
    const { container } = render(<ProviderGlyph provider="nope-not-real" />);
    expect(container.querySelector('svg')).toHaveAttribute(
      'data-provider-glyph',
      FALLBACK_PROVIDER_GLYPH_KEY,
    );
  });

  it('renders filled marks with fill and stroke marks with stroke', () => {
    const filled = render(<ProviderGlyph provider="anthropic" color="red" />);
    expect(filled.container.querySelector('svg')).toHaveAttribute('fill', 'red');
    const stroked = render(<ProviderGlyph provider="groq" color="blue" />);
    expect(stroked.container.querySelector('svg')).toHaveAttribute('stroke', 'blue');
  });
});

describe('ProviderMark keeps its public API', () => {
  it('renders the Kumi glyph for the provider, honouring size and muted', () => {
    const { container } = render(<ProviderMark provider="anthropic" size={26} muted />);
    const svg = container.querySelector('svg');
    expect(svg).toHaveAttribute('data-provider-glyph', 'anthropic');
    expect(svg).toHaveAttribute('width', '26');
    expect(svg).toHaveAttribute('fill', 'var(--text-muted)');
  });

  it('renders the fallback glyph for a HARU provider without a mark', () => {
    const { container } = render(<ProviderMark provider="glm" />);
    const svg = container.querySelector('svg');
    expect(svg).toHaveAttribute('data-provider-glyph', FALLBACK_PROVIDER_GLYPH_KEY);
    expect(svg).toHaveAttribute('stroke', 'var(--text-main)');
  });
});
