import { describe, expect, it } from 'vitest';
import { diffChars, parseUnifiedDiff } from '../diff';

/**
 * Bounded-performance contract. The assertions are deliberately generous
 * ceilings (the point is a regression guard, not a micro-benchmark); the
 * measured number is logged so a slowdown is visible in CI output.
 */
function buildLargeDiff(files = 50, linesPerFile = 200): string {
  const out: string[] = [];
  for (let f = 0; f < files; f += 1) {
    out.push(`diff --git a/src/file${f}.ts b/src/file${f}.ts`);
    out.push('index 1111111..2222222 100644');
    out.push(`--- a/src/file${f}.ts`);
    out.push(`+++ b/src/file${f}.ts`);
    const context = linesPerFile / 2;
    const removed = linesPerFile / 4;
    const added = linesPerFile - context - removed;
    out.push(`@@ -1,${context + removed} +1,${context + added} @@`);
    for (let i = 0; i < context; i += 1) out.push(` context line ${i} of file ${f} with some payload`);
    for (let i = 0; i < removed; i += 1) out.push(`-removed line ${i} of file ${f} with some payload`);
    for (let i = 0; i < added; i += 1) out.push(`+added line ${i} of file ${f} with some payload`);
  }
  return out.join('\n');
}

function retainedChars(parsed: ReturnType<typeof parseUnifiedDiff>): number {
  let total = 0;
  for (const file of parsed.files) {
    for (const hunk of file.hunks) {
      total += hunk.header.length;
      for (const line of hunk.lines) total += line.text.length;
    }
  }
  return total;
}

describe('diff performance bounds', () => {
  it('parses a 10k-line / 50-file diff inside the bound', () => {
    const source = buildLargeDiff();
    const started = performance.now();
    const parsed = parseUnifiedDiff(source);
    const elapsed = performance.now() - started;
    console.info(`[diff-perf] parse 10k lines / 50 files: ${elapsed.toFixed(1)}ms`);
    expect(parsed.files).toHaveLength(50);
    expect(parsed.hunks.reduce((n, hunk) => n + hunk.lines.length, 0)).toBe(10_000);
    expect(parsed.truncated).toBeUndefined();
    // Allocation proxy: parsing copies the line text once (and hunk headers),
    // so retained text can never exceed the source it came from.
    expect(retainedChars(parsed)).toBeLessThanOrEqual(source.length);
    expect(elapsed).toBeLessThan(1_000);
  });

  it('character-diffs a window of paired lines inside the bound', () => {
    const pairs = Array.from({ length: 400 }, (_, i) => [
      `const value${i} = compute(${i}, "alpha");`,
      `const value${i} = compute(${i + 1}, "beta");`,
    ]);
    const started = performance.now();
    let segments = 0;
    for (const [before, after] of pairs) {
      const d = diffChars(before, after);
      if (d) segments += d.before.length + d.after.length;
    }
    const elapsed = performance.now() - started;
    console.info(`[diff-perf] 400 character-diff pairs: ${elapsed.toFixed(1)}ms`);
    expect(segments).toBeGreaterThan(0);
    expect(elapsed).toBeLessThan(1_000);
  });

  it('stops pathological input at the default ceiling', () => {
    const source = `@@ -1,200000 +1,200000 @@\n${'+x\n'.repeat(200_000)}`;
    const started = performance.now();
    const parsed = parseUnifiedDiff(source);
    const elapsed = performance.now() - started;
    console.info(`[diff-perf] 200k-line pathological parse: ${elapsed.toFixed(1)}ms`);
    expect(parsed.truncated).toBe(true);
    expect(parsed.hunks[0].lines.length).toBeLessThanOrEqual(100_000);
    expect(elapsed).toBeLessThan(2_000);
  });
});
