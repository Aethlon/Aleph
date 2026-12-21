/**
 * Pure-function coverage for symbolChainAtLine (src/components/panels/
 * OutlinePanel.tsx) - the breadcrumb-style ancestry walk reused by the
 * outline's active-symbol highlight.
 */
import { describe, it, expect, vi } from 'vitest';

// Keep the import graph light: stub the shared-symbols hook so the real
// hook (and its monaco/LSP transitive deps) never loads.
vi.mock('../../../hooks/useDocumentSymbols', () => ({
  useDocumentSymbols: () => ({ symbols: [], loading: false }),
}));

import { symbolChainAtLine } from '../OutlinePanel';
import type { DocumentSymbolNode } from '../../../hooks/useDocumentSymbols';

function sym(name: string, startLine: number, endLine: number, children?: DocumentSymbolNode[]): DocumentSymbolNode {
  return {
    name,
    kind: 12,
    range: { start: { line: startLine, character: 0 }, end: { line: endLine, character: 0 } },
    children,
  };
}

describe('symbolChainAtLine', () => {
  it('returns [] when there are no symbols', () => {
    expect(symbolChainAtLine([], 5)).toEqual([]);
  });

  it('returns [] when no symbol contains the line', () => {
    const symbols = [sym('a', 0, 3), sym('b', 10, 20)];
    expect(symbolChainAtLine(symbols, 7)).toEqual([]);
  });

  it('returns the single containing symbol for flat trees', () => {
    const symbols = [sym('alpha', 2, 8)];
    expect(symbolChainAtLine(symbols, 4)).toEqual(['alpha']);
  });

  it('treats ranges as inclusive on both boundaries (LSP 0-based lines)', () => {
    const symbols = [sym('edge', 5, 9)];
    expect(symbolChainAtLine(symbols, 5)).toEqual(['edge']);
    expect(symbolChainAtLine(symbols, 9)).toEqual(['edge']);
  });

  it('descends through nested children outermost-first', () => {
    const symbols = [
      sym('Outer', 0, 40, [sym('Inner', 5, 15, [sym('Leaf', 8, 10)])]),
      sym('OtherTopLevel', 50, 60),
    ];
    expect(symbolChainAtLine(symbols, 9)).toEqual(['Outer', 'Inner', 'Leaf']);
    expect(symbolChainAtLine(symbols, 6)).toEqual(['Outer', 'Inner']);
    expect(symbolChainAtLine(symbols, 55)).toEqual(['OtherTopLevel']);
  });

  it('picks the first matching sibling when ranges overlap', () => {
    const symbols = [sym('first', 0, 30), sym('second', 0, 30)];
    expect(symbolChainAtLine(symbols, 12)).toEqual(['first']);
  });
});
