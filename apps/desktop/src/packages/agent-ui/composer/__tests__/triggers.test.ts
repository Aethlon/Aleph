import { describe, expect, it } from 'vitest';
import { detectComposerTriggers } from '../useMentions';

describe('composer triggers', () => {
  it('detects /, @ and # at the caret', () => {
    expect(detectComposerTriggers('/com', 4)).toEqual({ slash: 'com', at: null, hash: null });
    expect(detectComposerTriggers('look @src/ma', 12)).toEqual({ slash: null, at: 'src/ma', hash: null });
    expect(detectComposerTriggers('use #Button', 11)).toEqual({ slash: null, at: null, hash: 'Button' });
  });

  it('gives a trailing slash trigger precedence over earlier @ and # tokens', () => {
    expect(detectComposerTriggers('/skill', 6).slash).toBe('skill');
    expect(detectComposerTriggers('@file /skill', 12)).toEqual({ slash: 'skill', at: null, hash: null });
  });

  it('returns no trigger in plain prose', () => {
    expect(detectComposerTriggers('just text', 9)).toEqual({ slash: null, at: null, hash: null });
  });
});
