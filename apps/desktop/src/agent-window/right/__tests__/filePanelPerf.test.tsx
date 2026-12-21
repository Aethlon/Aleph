import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import FilePanel, { MAX_HIGHLIGHT_CHARS } from '../FilePanel';

/**
 * Preview bounds. Two hot spots:
 * - the file was re-split on every render (opening the LSP panel or pinning a
 *   line rebuilt the whole 3,000-line array);
 * - the whole file was handed to the synchronous lezer highlighter with no
 *   byte bound (3,000 lines can still be hundreds of megabytes).
 */

const core = vi.hoisted(() => ({ invoke: vi.fn() }));
const lezer = vi.hoisted(() => ({
  getLanguage: vi.fn(async () => null),
  highlightText: vi.fn(() => []),
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: core.invoke,
  convertFileSrc: (path: string) => path,
}));

vi.mock('../../../lib/api/agentLsp', () => ({
  agentLspView: vi.fn(async () => ({ op: 'symbols', symbols: [] })),
}));

vi.mock('../../../components/chat-code-lezer', () => lezer);

const LINE_COUNT = 3000;
const content = Array.from({ length: LINE_COUNT }, (_, index) => `const row${index} = ${index};`).join('\n');

beforeEach(() => {
  vi.clearAllMocks();
  core.invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
    if (command === 'agent_find_files') return { files: ['src/big.ts'] };
    if (command === 'agent_read_file') {
      const path = String(args?.path ?? 'src/big.ts');
      return {
        path,
        content: path === 'src/huge.ts' ? 'x'.repeat(MAX_HIGHLIGHT_CHARS + 1) : content,
        total_lines: path === 'src/huge.ts' ? 1 : LINE_COUNT,
        truncated: false,
      };
    }
    return null;
  });
});

describe('FilePanel preview bounds', () => {
  it('splits a 3,000-line preview once, not on every unrelated render', async () => {
    let splits = 0;
    const original = String.prototype.split;
    String.prototype.split = function (this: string, ...args: unknown[]) {
      if (this === content && args[0] === '\n') splits += 1;
      return (original as (...rest: unknown[]) => string[]).apply(this, args);
    } as typeof String.prototype.split;

    try {
      render(<FilePanel root="C:/p" initialPath="src/big.ts" />);
      await screen.findByRole('button', { name: 'Symbols' });
      await waitFor(() => expect(splits).toBeGreaterThan(0));
      // Count only the splits caused by renders after the file is already on screen.
      splits = 0;

      // Three unrelated state changes, each a full FilePanel render.
      fireEvent.click(screen.getByRole('button', { name: 'Symbols' }));
      await screen.findByLabelText('Close symbols');
      fireEvent.click(screen.getByLabelText('Close symbols'));
      fireEvent.click(screen.getByRole('button', { name: 'Diagnostics' }));
      await screen.findByLabelText('Close diagnostics');

      expect(splits).toBe(0);
    } finally {
      String.prototype.split = original;
    }
  });

  it('does not hand an over-bound file to the synchronous highlighter', async () => {
    lezer.getLanguage.mockClear();
    lezer.highlightText.mockClear();
    render(<FilePanel root="C:/p" initialPath="src/huge.ts" />);

    await waitFor(() => expect(document.querySelector('.haw-file-line')).toBeTruthy());
    // Let the post-commit highlight effect flush before asserting it did nothing.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(lezer.getLanguage).not.toHaveBeenCalled();
    expect(lezer.highlightText).not.toHaveBeenCalled();
  });
});
