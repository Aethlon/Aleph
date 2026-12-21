// @ts-expect-error - @types/node is not installed; vitest runs in node
import { readFileSync } from 'node:fs';
// @ts-expect-error - as above
import path from 'node:path';
import { describe, expect, it } from 'vitest';

declare const process: { cwd(): string };

function read(...segments: string[]): string {
  return readFileSync(path.join(process.cwd(), ...segments), 'utf8');
}

/** Source text of one top-level rule, so a later override cannot mask it. */
function rule(css: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const match = new RegExp(`(?:^|\\n)${escaped}\\s*\\{`).exec(css);
  expect(match, `${selector} must exist`).not.toBeNull();
  const start = (match?.index ?? 0) + (match?.[0].startsWith('\n') ? 1 : 0);
  const end = css.indexOf('}', start);
  return css.slice(start, end + 1);
}

const runtime = read('src', 'packages', 'agent-ui', 'trace', 'runtime-timeline.css');
const shell = read('src', 'agent-window', 'styles', 'shell.css');

describe('runtime timeline type scale contract', () => {
  it('keeps the row label on the xs token, whose floor is at least 12px', () => {
    expect(rule(runtime, '.haru-runtime-label')).toContain('font-size: var(--font-xs)');
    const token = /--font-xs:\s*clamp\(([\d.]+)px/.exec(shell);
    expect(token).not.toBeNull();
    expect(Number(token?.[1])).toBeGreaterThanOrEqual(12);
  });

  it('uses the smaller tokens only for meta, chips and the section label', () => {
    expect(rule(runtime, '.haru-runtime-summary')).toContain('font-size: var(--font-2xs)');
    expect(rule(runtime, '.haru-runtime-wait')).toContain('font-size: var(--font-2xs)');
    expect(rule(runtime, '.haru-runtime-title')).toContain('font-size: var(--font-3xs)');
    expect(rule(runtime, '.haru-runtime-status')).toContain('font-size: var(--font-3xs)');
    expect(rule(runtime, '.haru-runtime-count')).toContain('font-size: var(--font-3xs)');
  });

  it('keeps rows single-line with a real hit area', () => {
    const row = rule(runtime, '.haru-runtime-row');
    expect(row).toContain('min-height: 28px');
    expect(row).toMatch(/padding:\s*5px 6px/);
    expect(row).toContain('align-items: center');
    const summary = rule(runtime, '.haru-runtime-summary');
    expect(summary).toContain('white-space: nowrap');
    expect(summary).toContain('text-overflow: ellipsis');
    expect(summary).toContain('min-width: 0');
  });

  it('gives the status chip 2px/6px padding without a border', () => {
    const chip = rule(runtime, '.haru-runtime-status');
    expect(chip).toMatch(/padding:\s*2px 6px/);
    expect(chip).toContain('border: none');
  });

  it('drops the state chip before clipping on a narrow canvas', () => {
    expect(rule(runtime, '.haru-runtime')).toContain('container-type: inline-size');
    expect(runtime).toContain('@container (max-width: 380px)');
    expect(runtime).toMatch(/@container \(max-width: 380px\) \{\s*\.haru-runtime-status \{\s*display: none;/);
  });
});
