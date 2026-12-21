/**
 * The outline sits directly under the file tree in the same column, so the two
 * have to agree: one row height, one row treatment, one selection signal, and a
 * list a keyboard can walk. Those are all CSS-shaped or DOM-shaped facts, which
 * is why they are asserted here rather than eyeballed.
 *
 * The document-symbol hook is stubbed: it reaches for monaco and the language
 * server, and this file is about the rows the panel renders from a symbol list.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import type { DocumentSymbolNode } from '../../../hooks/useDocumentSymbols';

const h = vi.hoisted(() => ({
  symbols: [] as unknown[],
}));

vi.mock('../../../hooks/useDocumentSymbols', () => ({
  useDocumentSymbols: () => ({ symbols: h.symbols, loading: false, error: null }),
  useMonacoCursorLine: () => undefined,
}));

import { OutlinePanel } from '../OutlinePanel';

function range(startLine: number, endLine: number) {
  return {
    start: { line: startLine, character: 2 },
    end: { line: endLine, character: 0 },
  };
}

/** AppShell > handleSelect, then a top-level `tokens` variable. */
function symbols(): DocumentSymbolNode[] {
  return [
    {
      name: 'AppShell',
      kind: 5,
      range: range(0, 120),
      children: [
        { name: 'handleSelect', kind: 6, range: range(10, 24) },
      ],
    },
    { name: 'tokens', kind: 12, detail: 'css', range: range(30, 40) },
  ];
}

function renderOutline(over: { activeChain?: string[]; onJump?: (line: number, column?: number) => void } = {}) {
  const onJump = over.onJump ?? vi.fn();
  render(
    <OutlinePanel
      path="C:/proj/AppShell.tsx"
      onJump={onJump}
      activeChain={over.activeChain ?? []}
    />,
  );
  return { onJump };
}

function rowAt(index: number): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-outline-index="${index}"]`);
  if (!el) throw new Error(`no outline row at index ${index}`);
  return el;
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  h.symbols = symbols();
});

describe('outline - rows', () => {
  it('renders one shared row per symbol, with the mono affordance on the name', () => {
    renderOutline();
    expect(screen.getByRole('tree', { name: 'Document outline' })).toBeTruthy();
    const rows = screen.getAllByRole('treeitem');
    expect(rows).toHaveLength(3);
    for (const r of rows) {
      expect(r.className).toContain('haru-row');
      expect(r.querySelector('.haru-row-label')?.className).toContain('haru-row-label-mono');
    }
    // The signature detail is metadata, not part of the name.
    expect(rowAt(2).querySelector('.haru-row-meta')?.textContent).toBe('css');
  });

  it('nests by level and marks the cursor\'s chain as selected', () => {
    renderOutline({ activeChain: ['AppShell'] });
    expect(rowAt(0).getAttribute('aria-level')).toBe('1');
    expect(rowAt(1).getAttribute('aria-level')).toBe('2');
    expect(rowAt(0).getAttribute('aria-selected')).toBe('true');
    expect(rowAt(1).getAttribute('aria-selected')).toBe('false');
  });

  it('keeps one tab stop', () => {
    renderOutline();
    const tabbable = screen.getAllByRole('treeitem').filter((r) => r.getAttribute('tabindex') === '0');
    expect(tabbable).toHaveLength(1);
    expect(tabbable[0].getAttribute('data-outline-index')).toBe('0');
  });

  it('reports its symbol count to the host that prints the badge', () => {
    const seen: number[] = [];
    render(
      <OutlinePanel path="C:/proj/AppShell.tsx" onJump={() => {}} onCountChange={(n) => seen.push(n)} />,
    );
    expect(seen[seen.length - 1]).toBe(3);
  });
});

describe('outline - keyboard', () => {
  it('walks the rows and jumps with Enter', () => {
    const { onJump } = renderOutline();
    rowAt(0).focus();
    fireEvent.keyDown(rowAt(0), { key: 'ArrowDown' });
    expect(document.activeElement).toBe(rowAt(1));
    fireEvent.keyDown(rowAt(1), { key: 'Enter' });
    // LSP lines are 0-based; `onJump` takes monaco's 1-based numbering.
    expect(onJump).toHaveBeenCalledWith(11, 3);
  });

  it('collapses a node with ArrowLeft and expands it again with ArrowRight', () => {
    renderOutline();
    fireEvent.keyDown(rowAt(0), { key: 'ArrowLeft' });
    expect(screen.getAllByRole('treeitem')).toHaveLength(2);
    fireEvent.keyDown(rowAt(0), { key: 'ArrowRight' });
    expect(screen.getAllByRole('treeitem')).toHaveLength(3);
  });
});

describe('outline - empty states', () => {
  it('explains an empty outline instead of rendering a blank box', () => {
    h.symbols = [];
    renderOutline();
    expect(screen.getByText(/no symbols yet/i)).toBeTruthy();
    expect(screen.getByText(/language server/i)).toBeTruthy();
  });
});
