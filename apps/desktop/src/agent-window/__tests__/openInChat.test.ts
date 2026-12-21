import { afterEach, describe, expect, it, vi } from 'vitest';
import { COMPOSER_SEED_EVENT, openInChat } from '../../lib/windowAgent';

const original = window.location.pathname;

afterEach(() => {
  window.history.replaceState({}, '', original);
});

describe('openInChat', () => {
  it('seeds the composer locally when already in the agent webview', async () => {
    window.history.replaceState({}, '', '/agent.html');
    const seen = vi.fn();
    window.addEventListener(COMPOSER_SEED_EVENT, seen);
    const sent = await openInChat({ text: 'Use this snippet', title: 'snippet', source: 'code' });
    window.removeEventListener(COMPOSER_SEED_EVENT, seen);
    expect(sent).toBe(true);
    expect(seen).toHaveBeenCalledTimes(1);
    const event = seen.mock.calls[0][0] as CustomEvent;
    expect(event.detail).toMatchObject({ text: 'Use this snippet', source: 'code' });
  });

  it('rejects empty payloads', async () => {
    window.history.replaceState({}, '', '/agent.html');
    expect(await openInChat({ text: '   ' })).toBe(false);
  });
});
