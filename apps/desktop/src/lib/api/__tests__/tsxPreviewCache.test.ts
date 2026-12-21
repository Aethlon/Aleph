import { describe, expect, it } from 'vitest';
import {
  buildTsxPreviewHtml,
  getTsxPreviewCacheStats,
  resetTsxPreviewCaches,
  transpileTsxToJs,
} from '../tsxPreview';

/**
 * A large but realistic component: many JSX elements with attributes and
 * expressions, which is the shape the scanner-based transformer walks.
 */
function largeComponent(rows = 160): string {
  const body = Array.from(
    { length: rows },
    (_, i) =>
      `<div className="row-${i}" onClick={() => setCount(count + ${i})}>{title} row ${i} {count}</div>`,
  ).join('\n      ');
  return `import { useState } from 'react';
export function Big({ title = 'Big' }: { title?: string }) {
  const [count, setCount] = useState(0);
  return (
    <div className="big">
      ${body}
    </div>
  );
}`;
}

describe('tsxPreview caches', () => {
  it('compiles a source once and serves the cached result afterwards', () => {
    resetTsxPreviewCaches();
    const source = largeComponent();
    const first = transpileTsxToJs(source);
    const second = transpileTsxToJs(source);

    expect(second).toEqual(first);
    expect(second).not.toBe(first);
    const stats = getTsxPreviewCacheStats();
    expect(stats.transpileMisses).toBe(1);
    expect(stats.transpileHits).toBe(1);
  });

  it('never hands out mutable cached arrays', () => {
    resetTsxPreviewCaches();
    const source = 'export function Pill() { return <span>pill</span>; }';
    const first = transpileTsxToJs(source);
    first.exportNames.push('Injected');
    expect(transpileTsxToJs(source).exportNames).toEqual(['Pill']);
  });

  it('caches the built preview document by content', () => {
    resetTsxPreviewCaches();
    const files = [{ path: 'Big.tsx', content: largeComponent(80) }];
    const first = buildTsxPreviewHtml(files);
    const second = buildTsxPreviewHtml(files);

    expect(second).toBe(first);
    const stats = getTsxPreviewCacheStats();
    expect(stats.documentMisses).toBe(1);
    expect(stats.documentHits).toBe(1);
    expect(stats.transpileMisses).toBe(1);
    expect(stats.transpileHits).toBe(0);
  });

  it('reports cold vs warm compile time for a large component', () => {
    resetTsxPreviewCaches();
    const files = [{ path: 'Big.tsx', content: largeComponent(220) }];

    const coldStart = performance.now();
    const cold = buildTsxPreviewHtml(files);
    const coldMs = performance.now() - coldStart;

    const warmStart = performance.now();
    const warm = buildTsxPreviewHtml(files);
    const warmMs = performance.now() - warmStart;

    expect(warm).toBe(cold);
    // The warm call is a bounded cache lookup; it must not recompile.
    expect(getTsxPreviewCacheStats().documentHits).toBe(1);
    expect(warmMs).toBeLessThan(coldMs);
    // Keep the measurement visible in verbose runs.
    console.info(`[tsxPreview] cold=${coldMs.toFixed(2)}ms warm=${warmMs.toFixed(3)}ms`);
  });
});
