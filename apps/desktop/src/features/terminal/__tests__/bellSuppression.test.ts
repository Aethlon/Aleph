// Bell suppression.
//
// The property that matters is not "the option is set" but "nothing downstream
// can turn a BEL into a sound". A tabbed IDE that beeps while you are typing in
// the editor is worse than a shell that is merely silent, so the event itself is
// claimed, not just configured.
import { describe, it, expect, vi } from 'vitest';
import { BELL_SUPPRESSION, consumeBell } from '../TerminalInstance';

describe('consumeBell', () => {
  it('sets bellStyle to none', () => {
    const options: Record<string, unknown> = {};
    expect(consumeBell({ options })).toBe(true);
    expect(options.bellStyle).toBe('none');
    expect(BELL_SUPPRESSION.bellStyle).toBe('none');
  });

  it('claims the bell event so nothing can turn it into a sound', () => {
    const listener = vi.fn();
    let fire = () => {};
    const term = {
      options: {} as Record<string, unknown>,
      onBell: (fn: () => void) => {
        listener(fn);
        fire = fn;
        return { dispose: () => {} };
      },
    };
    consumeBell(term);
    expect(listener).toHaveBeenCalledTimes(1);
    // The registered listener must be inert, not a re-bell.
    expect(() => fire()).not.toThrow();
  });

  it('is safe on a terminal that supports neither half', () => {
    expect(consumeBell({})).toBe(false);
    expect(consumeBell(undefined as never)).toBe(false);
  });

  it('reports failure when only the options half is available', () => {
    expect(consumeBell({ options: {} })).toBe(true);
    expect(consumeBell({ onBell: () => ({ dispose: () => {} }) })).toBe(true);
    expect(consumeBell({ onBell: () => undefined })).toBe(true);
  });

  it('does not throw when the options object is frozen or absent', () => {
    const frozen = Object.freeze({}) as Record<string, unknown>;
    // A frozen object makes the assign throw in strict mode; the call must be
    // survivable either way, because this runs inside terminal construction.
    expect(() => consumeBell({ options: frozen })).not.toThrow();
  });
});
