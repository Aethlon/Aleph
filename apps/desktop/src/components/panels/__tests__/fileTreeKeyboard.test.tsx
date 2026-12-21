/**
 * The file tree is the densest list in the sidebar, so it is the one where
 * "nearly right" shows: a row height that drifts from the panel below it, a
 * selection that is only a colour, and a tree that can be scrolled with the
 * mouse but not walked with the keyboard.
 *
 * These assertions are about the three things the tree owns - the shared row
 * treatment, the selection signal and the keyboard - because those are exactly
 * the things a screenshot cannot settle and a class name cannot fail on.
 * `react-virtuoso` is stubbed the way `features/search/__tests__/SearchPanel`
 * stubs it: jsdom has no layout engine, so the real scroller renders nothing.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, cleanup } from '@testing-library/react';
import type { FileNode } from '../../../store/types';

vi.mock('react-virtuoso', () => ({
  Virtuoso: ({
    data,
    itemContent,
  }: {
    data?: { kind?: string }[];
    itemContent: (index: number, row: { kind?: string }) => React.ReactNode;
  }) => (
    <div data-testid="virtuoso">
      {(data ?? []).map((row, i) => (
        <div key={i}>{itemContent(i, row)}</div>
      ))}
    </div>
  ),
}));

import FileTree from '../FileTree';

const SRC = 'C:/proj/src';

/**
 * Row order of the fixture below. `flattenFileTree` sorts folders before files
 * and then walks depth-first, so the open `src/` comes first with its children
 * immediately under it: src, AppShell.tsx, tokens.css, readme.md.
 */
const SRC_DIR = 0;
const APPSHELL = 1;
const TOKENS = 2;
const README = 3;

/** src/ (open) -> AppShell.tsx, tokens.css  +  readme.md at the root. */
function tree(): FileNode[] {
  return [
    {
      name: 'readme.md',
      absolute_path: 'C:/proj/readme.md',
      is_dir: false,
    },
    {
      name: 'src',
      absolute_path: SRC,
      is_dir: true,
      children: [
        { name: 'AppShell.tsx', absolute_path: `${SRC}/AppShell.tsx`, is_dir: false },
        { name: 'tokens.css', absolute_path: `${SRC}/tokens.css`, is_dir: false },
      ],
    },
  ];
}

function renderTree(over: {
  selectedPath?: string;
  onToggle?: (path: string) => void;
  onSelect?: (path: string) => void;
  expandedPaths?: string[];
} = {}) {
  const onToggle = over.onToggle ?? vi.fn();
  const onSelect = over.onSelect ?? vi.fn();
  render(
    <FileTree
      nodes={tree()}
      expandedPaths={over.expandedPaths ?? [SRC]}
      onToggle={onToggle}
      onSelect={onSelect}
      selectedPath={over.selectedPath}
    />,
  );
  return { onToggle, onSelect };
}

/**
 * By row index, not by accessible name: a folder row's name also carries its
 * child count ("src 2"), which is what makes the index the stable handle here.
 */
function rowAt(index: number): HTMLElement {
  const el = document.querySelector<HTMLElement>(`[data-tree-index="${index}"]`);
  if (!el) throw new Error(`no row rendered at index ${index}`);
  return el;
}

beforeEach(() => {
  // `rowAt` reaches into the document, so a previous test's tree would answer
  // for the next one. Unmount it here rather than trusting auto-cleanup.
  cleanup();
  vi.clearAllMocks();
});

describe('file tree - rows', () => {
  it('renders every row on the shared row class, in a named tree', () => {
    renderTree();
    expect(screen.getByRole('tree', { name: 'Project files' })).toBeTruthy();
    const rows = screen.getAllByRole('treeitem');
    expect(rows).toHaveLength(4);
    for (const r of rows) expect(r.className).toContain('haru-row');
  });

  it('keeps one tab stop, on the selected row', () => {
    renderTree({ selectedPath: `${SRC}/tokens.css` });
    const tabbable = screen.getAllByRole('treeitem').filter((r) => r.getAttribute('tabindex') === '0');
    expect(tabbable).toHaveLength(1);
    expect(tabbable[0].getAttribute('title')).toBe(`${SRC}/tokens.css`);
  });

  it('marks the selected row for the stylesheet to signal, not just recolour', () => {
    renderTree({ selectedPath: `${SRC}/AppShell.tsx` });
    // `aria-selected` is what `.haru-row[aria-selected='true']` keys the accent
    // bar and the active wash on; the attribute is the contract.
    expect(rowAt(APPSHELL).getAttribute('aria-selected')).toBe('true');
    expect(rowAt(TOKENS).getAttribute('aria-selected')).toBe('false');
  });

  it('splits the extension off the name so a long name still shows its kind', () => {
    renderTree();
    const label = rowAt(APPSHELL).querySelector('.haru-row-label');
    expect(label?.textContent).toBe('AppShell.tsx');
    // The extension is the mono affordance; the stem is not.
    expect(label?.querySelector('.haru-row-label-mono')?.textContent).toBe('.tsx');
  });

  it('counts a folder\'s children in the shared badge', () => {
    renderTree();
    expect(rowAt(SRC_DIR).querySelector('.haru-badge')?.textContent).toBe('2');
    // A file has nothing to count, so it wears no chip at all.
    expect(rowAt(README).querySelector('.haru-badge')).toBeNull();
  });

  it('says what an empty folder is instead of printing nothing useful', () => {
    render(
      <FileTree
        nodes={[]}
        expandedPaths={[]}
        onToggle={() => {}}
        onSelect={() => {}}
      />,
    );
    expect(screen.getByText(/folder is empty/i)).toBeTruthy();
    expect(screen.getByText(/new file/i)).toBeTruthy();
  });
});

describe('file tree - keyboard', () => {
  it('walks the visible rows with the arrow keys, and stops at the ends', () => {
    renderTree();
    rowAt(SRC_DIR).focus();
    fireEvent.keyDown(rowAt(SRC_DIR), { key: 'ArrowDown' });
    expect(document.activeElement).toBe(rowAt(APPSHELL));
    fireEvent.keyDown(rowAt(APPSHELL), { key: 'ArrowDown' });
    expect(document.activeElement).toBe(rowAt(TOKENS));
    fireEvent.keyDown(rowAt(TOKENS), { key: 'ArrowUp' });
    expect(document.activeElement).toBe(rowAt(APPSHELL));
    // A tree does not wrap: up from the top row stays on it.
    fireEvent.keyDown(rowAt(SRC_DIR), { key: 'ArrowUp' });
    expect(document.activeElement).toBe(rowAt(SRC_DIR));
  });

  it('jumps to either end with Home and End', () => {
    renderTree();
    rowAt(APPSHELL).focus();
    fireEvent.keyDown(rowAt(APPSHELL), { key: 'End' });
    expect(document.activeElement).toBe(rowAt(README));
    fireEvent.keyDown(rowAt(README), { key: 'Home' });
    expect(document.activeElement).toBe(rowAt(SRC_DIR));
  });

  it('opens a closed folder with ArrowRight', () => {
    const { onToggle } = renderTree({ expandedPaths: [] });
    fireEvent.keyDown(rowAt(SRC_DIR), { key: 'ArrowRight' });
    expect(onToggle).toHaveBeenCalledWith(SRC);
  });

  it('closes an open folder with ArrowLeft', () => {
    const { onToggle } = renderTree({ expandedPaths: [SRC] });
    fireEvent.keyDown(rowAt(SRC_DIR), { key: 'ArrowLeft' });
    expect(onToggle).toHaveBeenCalledWith(SRC);
  });

  it('steps into an open folder with ArrowRight and out of a child with ArrowLeft', () => {
    renderTree();
    // Already open, so ArrowRight moves to the first child rather than
    // re-toggling the folder.
    fireEvent.keyDown(rowAt(SRC_DIR), { key: 'ArrowRight' });
    expect(document.activeElement).toBe(rowAt(APPSHELL));

    fireEvent.keyDown(rowAt(APPSHELL), { key: 'ArrowLeft' });
    expect(document.activeElement).toBe(rowAt(SRC_DIR));
  });

  it('opens a file with Enter and a folder with Space', () => {
    const { onSelect, onToggle } = renderTree();
    fireEvent.keyDown(rowAt(APPSHELL), { key: 'Enter' });
    expect(onSelect).toHaveBeenCalledWith(`${SRC}/AppShell.tsx`);
    fireEvent.keyDown(rowAt(SRC_DIR), { key: ' ' });
    expect(onToggle).toHaveBeenCalledWith(SRC);
  });
});
