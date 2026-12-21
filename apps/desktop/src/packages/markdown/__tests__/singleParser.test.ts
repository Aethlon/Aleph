import { describe, expect, it } from 'vitest';
import canonicalSource from '../diff.ts?raw';
import chatAdapterSource from '../../../components/chat/diff.ts?raw';
import reviewAdapterSource from '../../../agent-window/review/diff.ts?raw';
import * as canonical from '../diff';
import * as chatAdapter from '../../../components/chat/diff';
import * as reviewAdapter from '../../../agent-window/review/diff';

/**
 * Structural guard for the "one model, one parser" rule. The behavioural tests
 * prove the adapters agree with the canonical module; these read the sources so
 * a second LCS/parser implementation cannot quietly reappear in an adapter.
 */
describe('one diff parser', () => {
  it('the chat adapter is a pure re-export of the canonical module', () => {
    expect(chatAdapter.parseUnifiedDiff).toBe(canonical.parseUnifiedDiff);
    expect(chatAdapter.diffBeforeAfter).toBe(canonical.diffBeforeAfter);
    expect(chatAdapterSource).toMatch(/export \* from '\.\.\/\.\.\/packages\/markdown\/diff'/);
  });

  it('the review adapter projects the canonical model instead of parsing', () => {
    expect(reviewAdapter.lineStat).toBe(canonical.lineStats);
    expect(reviewAdapterSource).toContain('packages/markdown/diff');
    expect(reviewAdapterSource).not.toMatch(/function\s+lcsDiff/);
    expect(reviewAdapterSource).not.toMatch(/new\s+Int32Array/);
    expect(reviewAdapterSource).not.toMatch(/const\s+HUNK\s*=/);
  });

  it('the canonical module owns the only LCS implementation', () => {
    expect(canonicalSource).toMatch(/function\s+lcsDiff/);
    expect(canonicalSource).toMatch(/function\s+diffCore/);
  });

  it('the review projection agrees with the canonical parser', () => {
    const patch = ['--- a/x', '+++ b/x', '@@ -1 +1 @@', '-a', '+b'].join('\n');
    expect(reviewAdapter.parsePatch(patch)).toEqual(
      reviewAdapter.reviewLines(canonical.parseUnifiedDiff(patch)),
    );
  });
});
