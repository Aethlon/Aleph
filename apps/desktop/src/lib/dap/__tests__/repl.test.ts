import { describe, it, expect } from 'vitest';
import {
  buildReplRequest,
  buildSetExpressionRequest,
  buildWatchRequest,
  formatReplResult,
  isEvaluationRejection,
  REPL_RESULT_CAP,
  REPL_TRUNCATION_MARK,
  truncateReplResult,
} from '../repl';

describe('repl - buildReplRequest', () => {
  it('always sends context: "repl" - never null, never omitted', () => {
    const req = buildReplRequest('py-1', 'x + 1', 11);
    expect(req.context).toBe('repl');
    expect(Object.keys(req).sort()).toEqual(['context', 'expression', 'frameId', 'sessionId']);
  });

  it('carries the selected frame through', () => {
    expect(buildReplRequest('py-1', 'x', 42).frameId).toBe(42);
  });

  it('sends an explicit null frame while running, not undefined', () => {
    // `undefined` would serialise the whole key away, so the Rust side would
    // silently substitute the top of its mirrored stack instead.
    const req = buildReplRequest('py-1', 'x', null);
    expect(req.frameId).toBeNull();
    expect('frameId' in req).toBe(true);
    expect(buildReplRequest('py-1', 'x', undefined).frameId).toBeNull();
    expect(buildReplRequest('py-1', 'x', Number.NaN).frameId).toBeNull();
  });

  it('does not trim the expression - the adapter decides what is valid', () => {
    expect(buildReplRequest('py-1', ' x ', 1).expression).toBe(' x ');
  });
});

describe('repl - buildWatchRequest', () => {
  it('differs from the repl request only in the context field', () => {
    const repl = buildReplRequest('py-1', 'total', 3);
    const watch = buildWatchRequest('py-1', 'total', 3);
    expect(watch.context).toBe('watch');
    expect({ ...watch, context: null }).toEqual({ ...repl, context: null });
  });

  it('defaults the frame to null for an omitted frame', () => {
    expect(buildWatchRequest('py-1', 'x', null).frameId).toBeNull();
  });
});

describe('repl - buildSetExpressionRequest', () => {
  it('defaults to the watch context and nulls a missing frame', () => {
    expect(buildSetExpressionRequest('py-1', 'self.total', '9', undefined)).toEqual({
      sessionId: 'py-1',
      expression: 'self.total',
      value: '9',
      frameId: null,
      context: 'watch',
    });
  });

  it('honours an explicit context and frame', () => {
    const req = buildSetExpressionRequest('py-1', 'x', '1', 5, 'repl');
    expect(req.context).toBe('repl');
    expect(req.frameId).toBe(5);
  });
});

describe('repl - truncateReplResult', () => {
  it('leaves a short result untouched', () => {
    expect(truncateReplResult('42', 10)).toEqual({
      text: '42',
      truncated: false,
      originalLength: 2,
      dropped: 0,
    });
  });

  it('clips and reports what it dropped', () => {
    const long = 'abcdefghij'; // 10
    const out = truncateReplResult(long, 4);
    expect(out.text).toBe(`abcd${REPL_TRUNCATION_MARK}`);
    expect(out.truncated).toBe(true);
    expect(out.originalLength).toBe(10);
    expect(out.dropped).toBe(6);
  });

  it('a result exactly at the cap is not marked truncated', () => {
    const out = truncateReplResult('abcd', 4);
    expect(out.truncated).toBe(false);
    expect(out.text).toBe('abcd');
  });

  it('one character over the cap IS truncated', () => {
    const out = truncateReplResult('abcde', 4);
    expect(out.truncated).toBe(true);
    expect(out.dropped).toBe(1);
  });

  it('an empty result is not truncated', () => {
    expect(truncateReplResult('', 4)).toMatchObject({ text: '', truncated: false, dropped: 0 });
  });

  it('a negative cap disables clipping rather than throwing', () => {
    const out = truncateReplResult('abcdef', -1);
    expect(out.text).toBe('abcdef');
    expect(out.truncated).toBe(false);
  });

  it('the default cap is a sane ceiling, not unlimited', () => {
    expect(REPL_RESULT_CAP).toBeGreaterThan(0);
    const out = truncateReplResult('y'.repeat(REPL_RESULT_CAP + 1));
    expect(out.truncated).toBe(true);
    expect(out.text.length).toBe(REPL_RESULT_CAP + REPL_TRUNCATION_MARK.length);
  });
});

describe('repl - formatReplResult', () => {
  it('appends the type when the adapter gave one', () => {
    expect(formatReplResult('41', 'int')).toBe('41 (int)');
  });

  it('omits the type when there was none', () => {
    expect(formatReplResult('41', null)).toBe('41');
    expect(formatReplResult('41', '')).toBe('41');
  });

  it('clips before appending the type', () => {
    expect(formatReplResult('abcdefgh', 'str', 4)).toBe(`abcd… (str)`);
  });
});

describe('repl - isEvaluationRejection', () => {
  it('recognises the adapter refusing an expression', () => {
    expect(isEvaluationRejection("cannot evaluate 'x'")).toBe(true);
    expect(isEvaluationRejection('NameError: name x is not defined')).toBe(false);
    expect(isEvaluationRejection('unsupported expression')).toBe(true);
  });

  it('does not claim a generic transport error', () => {
    expect(isEvaluationRejection('invoke failed')).toBe(false);
  });
});
