import { describe, expect, it } from 'vitest';
import {
  describeRunFailure,
  isConfigFailure,
  isVisionFailure,
  providerHint,
} from '../runFailure';

describe('providerHint', () => {
  it('names the credential fix for auth failures', () => {
    expect(providerHint('HTTP 401: invalid api key')).toContain('rejected this credential');
    expect(providerHint('403 Forbidden')).toContain('Settings → Providers');
  });

  it('separates rate limits from configuration failures', () => {
    const message = 'HTTP 429 rate limit exceeded; retry-after: 12';
    expect(providerHint(message)).toContain('rate-limiting');
    expect(isConfigFailure(message)).toBe(false);
  });

  it('flags unknown models as configuration, not transient', () => {
    const message = 'HTTP 404: The model `gpt-nope` does not exist';
    expect(providerHint(message)).toContain('not available on this provider');
    expect(isConfigFailure(message)).toBe(true);
  });

  it('points image rejections at vision-capable models', () => {
    expect(
      providerHint('HTTP 400: image_url is not supported by this model'),
    ).toContain('vision-capable model');
    expect(providerHint('unsupported content type: image/png')).toContain('Remove the attachment');
    expect(isVisionFailure('HTTP 400: image_url is not supported by this model')).toBe(true);
    expect(isVisionFailure('unsupported content type: image/png')).toBe(true);
    expect(isVisionFailure('the tool call failed')).toBe(false);
  });

  it('explains timeouts and context overflow', () => {
    expect(providerHint('request timed out after 120s')).toContain('stopped responding');
    expect(providerHint('maximum context length exceeded')).toContain('context window is full');
  });

  it('stays quiet for messages it cannot classify', () => {
    expect(providerHint('the tool call failed')).toBeNull();
    expect(providerHint(null)).toBeNull();
    expect(isConfigFailure('the tool call failed')).toBe(false);
  });
});

describe('describeRunFailure', () => {
  const cases = [
    {
      message: 'HTTP 429: {"error":{"type":"FreeUsageLimitError","message":"free usage limit"}}',
      kind: 'free-usage-limit',
    },
    { message: 'HTTP 402 Payment Required: empty balance', kind: 'insufficient-balance' },
    { message: 'HTTP 429 rate limit exceeded; retry-after: 12', kind: 'rate-limit' },
    { message: 'HTTP 401: invalid api key', kind: 'auth' },
    { message: 'HTTP 404: The model `gpt-nope` does not exist', kind: 'model-not-found' },
    { message: 'connect ECONNREFUSED 127.0.0.1:1420', kind: 'network' },
    { message: 'request timed out after 120s', kind: 'timeout' },
    { message: 'maximum context length exceeded', kind: 'context' },
    { message: 'HTTP 400: image_url is not supported by this model', kind: 'vision' },
    { message: 'internal error: worker crashed', kind: 'internal' },
    { message: 'the tool call failed', kind: 'unknown' },
  ] as const;

  it('classifies every failure class', () => {
    for (const { message, kind } of cases) {
      expect(describeRunFailure(message).kind, message).toBe(kind);
    }
  });

  it('always returns a short title, one plain line and an action', () => {
    for (const { message } of cases) {
      const info = describeRunFailure(message);
      const words = info.title.trim().split(/\s+/);
      expect(words.length, info.title).toBeGreaterThanOrEqual(2);
      expect(words.length, info.title).toBeLessThanOrEqual(4);
      expect(info.explanation).not.toMatch(/\n|\{|\}|stack|Traceback/i);
      expect(info.primaryAction).toMatch(/^(switch-model|retry|open-settings)$/);
    }
  });

  it('explains Zen free models simply and offers a way out', () => {
    const info = describeRunFailure('FreeUsageLimitError: free usage limit reached');
    expect(info.freeModel).toBe(true);
    expect(info.title).toBe('Free model unavailable');
    expect(info.explanation).toContain('only works in OpenCode');
    expect(info.explanation).toContain('Switch to a Go model');
    expect(info.primaryAction).toBe('switch-model');
    expect(info.secondaryAction).toBe('open-settings');
  });

  it('still returns a generic reading for empty or unknown input', () => {
    for (const message of ['', null, undefined, 'boom']) {
      const info = describeRunFailure(message);
      expect(info.kind).toBe('unknown');
      expect(info.title).toBe('Request failed');
      expect(info.primaryAction).toBe('retry');
    }
  });
});
