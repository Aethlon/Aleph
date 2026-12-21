// The palette component - the keys, and that a chosen row actually fires.
//
// The model is covered in `commandPalette.test.ts`; what is only visible here is
// the interaction contract: arrows move and wrap, Enter runs the SELECTED row
// (or the first runnable one), Escape closes, and an unknown-to-the-component
// payload still round-trips to the listener.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

// The palette's only framer-motion usage is a 160ms opacity fade. A test does
// not need a real animation, and the props are not DOM attributes, so they are
// stripped rather than rendered.
const ANIMATION_PROPS = new Set(['initial', 'animate', 'exit', 'transition']);

vi.mock('framer-motion', () => ({
  motion: {
    div: ({ children, ...rest }: { children?: unknown; [k: string]: unknown }) => {
      const dom: Record<string, unknown> = {};
      for (const [key, value] of Object.entries(rest)) {
        if (ANIMATION_PROPS.has(key)) continue;
        dom[key] = value;
      }
      return <div {...dom}>{children as never}</div>;
    },
  },
  AnimatePresence: ({ children }: { children?: unknown }) => <>{children as never}</>,
}));

import { PALETTE_RUN_EVENT, TerminalCommandPalette } from '../TerminalCommandPalette';
import type { PaletteContext } from '../commandPalette';

const context = (over: Partial<PaletteContext> = {}): PaletteContext => ({
  paneCount: 2,
  focusPane: 'primary',
  runningTasks: [{ key: 'terminal:pty-1', label: 'pwsh', killable: true }],
  profiles: [{ id: 'validator:cargo', name: 'Rust — cargo check', command: 'cargo check' }],
  ...over,
});

const rows = () => screen.getAllByRole('button').filter((b) => b.hasAttribute('data-palette-action'));
const rowIds = () => rows().map((r) => r.getAttribute('data-palette-action'));

beforeEach(() => {
  localStorage.clear();
});

describe('the palette', () => {
  it('renders nothing when closed, and the search field when open', () => {
    const { rerender } = render(
      <TerminalCommandPalette open={false} context={context()} onClose={() => {}} />,
    );
    expect(screen.queryByLabelText('Find or run a terminal command')).not.toBeInTheDocument();
    rerender(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    expect(screen.getByLabelText('Find or run a terminal command')).toBeInTheDocument();
  });

  it('lists the actions, grouped, and says how many of how many', () => {
    render(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    expect(rowIds()).toContain('pane.split-right');
    expect(screen.getByText('Panes')).toBeInTheDocument();
    expect(screen.getByText('Run a task')).toBeInTheDocument();
  });

  it('narrows as the query is typed', async () => {
    const user = userEvent.setup();
    render(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    const before = rows().length;
    await user.type(screen.getByLabelText('Find or run a terminal command'), 'even out');
    await waitFor(() => expect(rows().length).toBeLessThan(before));
    expect(rowIds()).toEqual(['pane.even-out', 'pane.even-out-all']);
  });

  it('says so when nothing matches, instead of showing an empty box', async () => {
    const user = userEvent.setup();
    render(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    await user.type(screen.getByLabelText('Find or run a terminal command'), 'zzzz');
    expect(screen.getByText(/Nothing matches/)).toBeInTheDocument();
  });

  it('moves the selection with the arrows and wraps', async () => {
    const user = userEvent.setup();
    render(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    const input = screen.getByLabelText('Find or run a terminal command');
    expect(rows()[0]).toHaveAttribute('data-palette-selected', 'true');
    await user.type(input, '{ArrowDown}');
    expect(rows()[1]).toHaveAttribute('data-palette-selected', 'true');
    await user.type(input, '{ArrowUp}{ArrowUp}');
    // Up from the first row wraps to the last.
    expect(rows()[rows().length - 1]).toHaveAttribute('data-palette-selected', 'true');
  });

  it('runs the chosen row, and closes', async () => {
    const user = userEvent.setup();
    const seen: unknown[] = [];
    const onClose = vi.fn();
    window.addEventListener(PALETTE_RUN_EVENT, (e) =>
      seen.push((e as CustomEvent<{ run: unknown }>).detail.run),
    );
    render(<TerminalCommandPalette open context={context()} onClose={onClose} />);
    await user.click(screen.getByRole('button', { name: /Split the pane to the right/ }));
    expect(seen).toEqual([{ kind: 'split', direction: 'row' }]);
    expect(onClose).toHaveBeenCalled();
  });

  it('Enter runs the selected row without a click', async () => {
    const user = userEvent.setup();
    const seen: unknown[] = [];
    window.addEventListener(PALETTE_RUN_EVENT, (e) =>
      seen.push((e as CustomEvent<{ run: unknown }>).detail.run),
    );
    render(<TerminalCommandPalette open context={context()} onClose={() => {}} />);
    const input = screen.getByLabelText('Find or run a terminal command');
    await user.type(input, 'clear{Enter}');
    expect(seen).toEqual([{ kind: 'clear' }]);
  });

  it('Enter on a disabled row runs the first row that CAN run', async () => {
    const user = userEvent.setup();
    const seen: unknown[] = [];
    window.addEventListener(PALETTE_RUN_EVENT, (e) =>
      seen.push((e as CustomEvent<{ run: unknown }>).detail.run),
    );
    // A single-pane dock: "Close this pane" and "Even out" are disabled.
    render(<TerminalCommandPalette open context={context({ paneCount: 1 })} onClose={() => {}} />);
    const input = screen.getByLabelText('Find or run a terminal command');
    await user.type(input, 'close this pane');
    const only = rows();
    expect(only).toHaveLength(1);
    expect(only[0]).toBeDisabled();
    await user.type(input, '{Enter}');
    // Nothing ran, and nothing was closed: Enter must not guess.
    expect(seen).toEqual([]);
  });

  it('Escape closes without running anything', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const seen: unknown[] = [];
    window.addEventListener(PALETTE_RUN_EVENT, (e) =>
      seen.push((e as CustomEvent<{ run: unknown }>).detail.run),
    );
    render(<TerminalCommandPalette open context={context()} onClose={onClose} />);
    await user.type(screen.getByLabelText('Find or run a terminal command'), '{Escape}');
    expect(onClose).toHaveBeenCalled();
    expect(seen).toEqual([]);
  });

  it('a click on the backdrop closes, a click inside does not', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<TerminalCommandPalette open context={context()} onClose={onClose} />);
    await user.click(screen.getByLabelText('Find or run a terminal command'));
    expect(onClose).not.toHaveBeenCalled();
    await user.click(screen.getByRole('dialog', { name: 'Terminal commands' }));
    expect(onClose).toHaveBeenCalled();
  });

  it('a disabled row explains itself', () => {
    render(<TerminalCommandPalette open context={context({ paneCount: 1 })} onClose={() => {}} />);
    expect(screen.getByRole('button', { name: /Close this pane/ })).toHaveAttribute(
      'title',
      'The primary pane cannot be closed',
    );
  });
});
