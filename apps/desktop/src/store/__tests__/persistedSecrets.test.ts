/**
 * A provider API key must never reach `localStorage`.
 *
 * The key used to be persisted: `profile` went into the `haru-storage` blob
 * whole, and `profile.aiEditApiKey` is a live credential. That put a working
 * provider secret on disk in plaintext, beside theme and layout preferences, in
 * a file anything running as this user can read.
 *
 * The authoritative copy already lives in the backend's encrypted credential
 * store, and AppShell rehydrates the key into memory at boot, so nothing is lost
 * by dropping it here — including for the BYOK path, which only needs the key
 * while a request is being signed.
 */
import { describe, it, expect } from 'vitest';

import { stripPersistedSecrets } from '../index';

describe('persisted profile', () => {
  it('drops the BYOK key', () => {
    const out = stripPersistedSecrets({
      displayName: 'jenit',
      hasOnboarded: true,
      aiEditApiKey: 'sk-live-actuallysecret',
      aiEditApiProvider: 'anthropic',
    });
    expect(out).not.toHaveProperty('aiEditApiKey');
    expect(JSON.stringify(out)).not.toContain('actuallysecret');
  });

  it('keeps every non-secret field, including the provider id', () => {
    const out = stripPersistedSecrets({
      displayName: 'jenit',
      plan: 'free',
      aiEditApiKey: 'sk-live-actuallysecret',
      aiEditApiProvider: 'anthropic',
      aiModel: 'claude-sonnet-4',
    });
    // The provider id and model are preferences, not secrets, and the Settings
    // tab and model picker both read them back.
    expect(out.aiEditApiProvider).toBe('anthropic');
    expect(out.aiModel).toBe('claude-sonnet-4');
    expect(out.displayName).toBe('jenit');
    expect(out.plan).toBe('free');
  });

  it('is a no-op when there is no key, so it never allocates needlessly', () => {
    const profile: { aiEditApiKey?: string } = { displayName: 'jenit', hasOnboarded: true } as {
      aiEditApiKey?: string;
      displayName: string;
      hasOnboarded: boolean;
    };
    expect(stripPersistedSecrets(profile)).toBe(profile);
    expect(stripPersistedSecrets(undefined)).toBeUndefined();
  });

  it('does not mutate its input', () => {
    // The store hands `state.profile` straight in; mutating it would write the
    // secret back into live state on the way to being stripped.
    const profile = { displayName: 'jenit', aiEditApiKey: 'sk-live-actuallysecret' };
    stripPersistedSecrets(profile);
    expect(profile.aiEditApiKey).toBe('sk-live-actuallysecret');
  });
});