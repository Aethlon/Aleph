import { describe, expect, it } from 'vitest';
import { commentAnchor, parsePatch } from '../diff';

const PATCH = `diff --git a/src/a.ts b/src/a.ts
index 1111111..2222222 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -1,3 +1,4 @@
 const a = 1;
-const b = 2;
+const b = 3;
+const c = 4;
 export { a };
`;

describe('review diff parser', () => {
  it('tracks old and new line numbers through a hunk', () => {
    const lines = parsePatch(PATCH);
    const adds = lines.filter((l) => l.kind === 'add');
    const dels = lines.filter((l) => l.kind === 'del');
    const context = lines.filter((l) => l.kind === 'context');

    expect(adds.map((l) => l.newLine)).toEqual([2, 3]);
    expect(dels.map((l) => l.oldLine)).toEqual([2]);
    expect(context.map((l) => [l.oldLine, l.newLine])).toEqual([
      [1, 1],
      [3, 4],
    ]);
  });

  it('anchors comments on the correct side', () => {
    const lines = parsePatch(PATCH);
    expect(commentAnchor(lines.find((l) => l.kind === 'add')!)).toEqual({ line: 2, side: 'new' });
    expect(commentAnchor(lines.find((l) => l.kind === 'del')!)).toEqual({ line: 2, side: 'old' });
    expect(commentAnchor(lines.find((l) => l.kind === 'hunk')!)).toBeNull();
  });
});
