/**
 * Diagnostic enrichment: the Problems panel and monaco's marker hover render a
 * message, a severity and a source - nothing else - so `code`, the
 * Unnecessary/Deprecated tags and `relatedInformation` have to be folded into
 * the message to be visible at all. Everything the servers need back
 * (`range`, `data`, `codeDescription`) must survive untouched, because the
 * exact payload is what `textDocument/codeAction` matches on.
 */
import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('../../../store', () => ({
  useStore: { getState: () => ({ addNotification: vi.fn() }) },
}));

import { normalizeDiagnostic, normalizeDiagnostics } from '../lspStore';

const range = { start: { line: 3, character: 2 }, end: { line: 3, character: 9 } };

describe('normalizeDiagnostic', () => {
  it('appends the rule code', () => {
    expect(normalizeDiagnostic({ range, message: "Cannot find name 'x'.", code: 2304 }).message).toBe(
      "Cannot find name 'x'. [2304]",
    );
    expect(normalizeDiagnostic({ range, message: 'oops', code: 'no-unused-vars' }).message).toBe('oops [no-unused-vars]');
  });

  it('marks Unnecessary and Deprecated, defaulting their severity to Hint', () => {
    const unnecessary = normalizeDiagnostic({ range, message: 'unused', tags: [1] });
    expect(unnecessary.message).toBe('unused (unnecessary)');
    expect(unnecessary.severity).toBe(4);

    const deprecated = normalizeDiagnostic({ range, message: 'old api', tags: [2], severity: 3 });
    expect(deprecated.message).toBe('old api (deprecated)');
    expect(deprecated.severity).toBe(3);

    // Both tags at once: one label, not two.
    expect(normalizeDiagnostic({ range, message: 'x', tags: [1, 2] }).message).toBe('x (unnecessary)');
  });

  it('lists up to two related locations by file and 1-based line', () => {
    const diag = normalizeDiagnostic({
      range,
      message: 'assigning here',
      relatedInformation: [
        { location: { uri: 'file:///C:/p/b.ts', range }, message: 'declared here' },
        { location: { uri: 'file:///C:/p/c.ts', range }, message: 'used here' },
        { location: { uri: 'file:///C:/p/d.ts', range }, message: 'noise' },
      ],
    });
    expect(diag.message).toBe('assigning here ? b.ts:4 ? c.ts:4');
  });

  it('keeps the server payload intact and leaves a bare diagnostic untouched', () => {
    const rich = {
      range,
      message: 'm',
      severity: 1,
      source: 'ts',
      code: 1,
      tags: [2],
      data: { fix: 'x' },
      codeDescription: { href: 'https://example.test/1' },
    };
    const out = normalizeDiagnostic(rich);
    expect(out.data).toEqual({ fix: 'x' });
    expect(out.codeDescription).toEqual({ href: 'https://example.test/1' });
    expect(out.source).toBe('ts');
    // An explicit severity is never rewritten.
    expect(out.severity).toBe(1);

    const bare = { range, message: 'plain', severity: 2 };
    expect(normalizeDiagnostic(bare)).toBe(bare);
  });

  it('never throws on a malformed entry', () => {
    // Nothing to decorate, so the entry is passed through untouched - the
    // marker path reads `message` defensively.
    expect(normalizeDiagnostic(null).message ?? '').toBe('');
    expect(normalizeDiagnostic({ message: 'no range' }).message).toBe('no range');
    expect(normalizeDiagnostic({ range, message: 'x', tags: 'nope' }).message).toBe('x');
    expect(normalizeDiagnostic({ range, message: 'x', relatedInformation: [{}] }).message).toBe('x');
  });
});

describe('normalizeDiagnostics', () => {
  it('maps the publishDiagnostics array and rejects anything else', () => {
    const list = normalizeDiagnostics([
      { range, message: 'a', code: 1 },
      { range, message: 'b' },
    ]);
    expect(list).toHaveLength(2);
    expect(list[0]?.message).toBe('a [1]');
    expect(normalizeDiagnostics(undefined)).toEqual([]);
    expect(normalizeDiagnostics({ nope: true })).toEqual([]);
  });
});
