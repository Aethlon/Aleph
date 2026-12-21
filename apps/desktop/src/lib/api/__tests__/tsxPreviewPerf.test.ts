import { beforeEach, describe, expect, it } from 'vitest';
import {
  buildComponentDocument,
  buildComponentDocumentAsync,
  getComponentDocumentCacheStats,
  resetComponentApiCaches,
} from '../components';
import {
  getTsxPreviewCacheStats,
  resetTsxPreviewCaches,
  transpileTsxToJs,
} from '../tsxPreview';

/**
 * Bounded-performance contract for the heaviest preview path. The bounds are
 * generous ceilings (a regression guard, not a micro-benchmark); every number
 * is logged so a slowdown is visible in CI output.
 *
 * Baseline before the fix (500 KB TSX, this machine):
 *   transpile cold 51.1ms · warm 1.2ms
 *   document cold 14.8ms · warm 7.5ms (re-hashed 500 KB on every call)
 *   ComponentCanvas built the document twice per selection (effect + memo).
 */
const TARGET_BYTES = 500 * 1024;

function largeTsx(targetBytes = TARGET_BYTES): string {
  const row = (i: number) =>
    `      <div className="row-${i}" onClick={() => setCount(count + ${i})} title="row ${i}">\n` +
    `        <span>{title} row ${i}</span>\n` +
    `        <button type="button" disabled={count > ${i}}>{count}</button>\n` +
    `      </div>\n`;
  let body = '';
  let i = 0;
  while (body.length < targetBytes) body += row(i++);
  return (
    `import { useState } from 'react';\n` +
    `export function Big({ title = 'Big' }: { title?: string }) {\n` +
    `  const [count, setCount] = useState(0);\n` +
    `  return (\n    <div className="big">\n${body}    </div>\n  );\n}\n`
  );
}

describe('tsxPreview performance bounds', () => {
  beforeEach(() => {
    resetComponentApiCaches();
    resetTsxPreviewCaches();
  });

  it('compiles a 500 KB component once, then serves it from cache', () => {
    const source = largeTsx();
    const coldStart = performance.now();
    transpileTsxToJs(source);
    const coldMs = performance.now() - coldStart;

    const warmStart = performance.now();
    transpileTsxToJs(source);
    const warmMs = performance.now() - warmStart;

    console.info(
      `[tsx-perf] 500 KB transpile cold=${coldMs.toFixed(1)}ms warm=${warmMs.toFixed(2)}ms`,
    );
    expect(getTsxPreviewCacheStats().transpileHits).toBe(1);
    expect(coldMs).toBeLessThan(2_000);
    expect(warmMs).toBeLessThan(Math.max(50, coldMs));
  });

  it('keeps the synchronous document build bounded on repeat calls', () => {
    const files = [{ path: 'Big.tsx', content: largeTsx() }];
    const coldStart = performance.now();
    buildComponentDocument(files);
    const coldMs = performance.now() - coldStart;

    const warmStart = performance.now();
    const warm = buildComponentDocument(files);
    const warmMs = performance.now() - warmStart;

    console.info(`[tsx-perf] document cold=${coldMs.toFixed(1)}ms warm=${warmMs.toFixed(2)}ms`);
    expect(warm).toContain('__haruReact.mount');
    expect(warmMs).toBeLessThan(200);
    expect(getComponentDocumentCacheStats().hits).toBe(1);
  });

  it('returns from the async build before compiling a 500 KB source', async () => {
    const files = [{ path: 'Big.tsx', content: largeTsx() }];
    const started = performance.now();
    const pending = buildComponentDocumentAsync(files);
    const callMs = performance.now() - started;

    const html = await pending;
    const totalMs = performance.now() - started;

    console.info(
      `[tsx-perf] async build call=${callMs.toFixed(2)}ms total=${totalMs.toFixed(1)}ms`,
    );
    expect(html).toContain('__haruReact.mount');
    // The call that runs on the render path only schedules the compile.
    expect(callMs).toBeLessThan(50);
    const stats = getComponentDocumentCacheStats();
    expect(stats.asyncBuilds).toBe(1);
  });

  it('drops an aborted build instead of caching it', async () => {
    const files = [{ path: 'Big.tsx', content: largeTsx() }];
    const controller = new AbortController();
    const pending = buildComponentDocumentAsync(files, { signal: controller.signal });
    controller.abort();
    await expect(pending).resolves.toBe('');
    expect(getComponentDocumentCacheStats().misses).toBe(1);
    expect(getComponentDocumentCacheStats().hits).toBe(0);
  });
});
