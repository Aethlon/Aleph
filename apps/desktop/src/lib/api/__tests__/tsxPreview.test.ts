import { describe, expect, it } from 'vitest';
import { buildComponentDocument } from '../components';

describe('tsxPreview', () => {
  it('transpiles a standalone React TSX component into a runnable preview HTML document', () => {
    const html = buildComponentDocument([
      {
        path: 'ProgressTracker.tsx',
        content: `"use client";
import { useState, type ReactNode } from "react";
export type ProgressStep = { id: string; label: string; done?: boolean; icon?: ReactNode };
export function ProgressTracker({ title = "Demo", steps = [] }: { title?: string; steps: ProgressStep[] }) {
  const [count, setCount] = useState(0);
  return (
    <div className="box">
      <h3>{title}</h3>
      <button type="button" onClick={() => setCount(count + 1)}>{count}</button>
    </div>
  );
}`,
      },
    ]);

    expect(html).toContain('<!doctype html>');
    expect(html).toContain('__haruReact.mount');
    expect(html).toContain('function ProgressTracker');
    expect(html).not.toContain('import { useState');
    expect(html).not.toContain('export type ProgressStep');
  });

  it('mounts every top-level component export and states the demo limits', () => {
    const html = buildComponentDocument([
      {
        path: 'Panel.tsx',
        content: `import { Card } from './card';
export function Panel() { return <section>Panel</section>; }
export function Badge() { return <span>Badge</span>; }`,
      },
    ]);

    expect(html).toContain('data-component-export');
    expect(html).toContain('"Panel"');
    expect(html).toContain('"Badge"');
    expect(html).toContain('Demo preview');
    expect(html).toContain('imports stripped (1)');
    expect(html).toContain('sample props');
  });
});
