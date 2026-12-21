import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import Chrome from '../Chrome';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import { setActiveSurface } from '../../../lib/surface';
import { setRailPageOpen } from '../../layout';

const ORIGINAL_WIDTH = window.innerWidth;

function setViewport(width: number): void {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
  fireEvent(window, new Event('resize'));
}

function resetStores() {
  setRailPageOpen(false);
  useAgentPrefs.setState({ railCollapsed: false });
  useAgentWindowStore.setState({
    view: 'conversation',
    openConversationId: 'thread-1',
    settingsOpen: false,
    composeOpen: false,
    composerFocusTick: 0,
  });
  setActiveSurface('agent');
}

beforeEach(resetStores);

afterEach(() => {
  cleanup();
  setRailPageOpen(false);
  setViewport(ORIGINAL_WIDTH);
  // The default surface for this document (`/`) is the IDE; restore it so a
  // leaked 'agent' cannot affect other suites in the same worker.
  setActiveSurface('ide');
});

describe('Chrome (ADE top bar)', () => {
  it('renders no Agent/IDE window switch or current-window badge', () => {
    const { container } = render(<Chrome />);

    expect(screen.queryByRole('group', { name: 'Switch window' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Switch to the IDE' })).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: 'Switch to the agent window' }),
    ).not.toBeInTheDocument();
    expect(screen.queryByTitle('Current window: Agent')).not.toBeInTheDocument();
    expect(container.querySelector('.haru-window-switch')).toBeNull();
    expect(container.querySelector('[aria-current="page"]')).toBeNull();
  });

  it('renders navigation controls, a tab and window buttons in the top bar', () => {
    const { container } = render(<Chrome />);

    const menubar = screen.getByLabelText('Agent window chrome');
    expect(menubar).toHaveAttribute('data-tauri-drag-region');
    expect(screen.queryByRole('button', { name: 'Home' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Hide sidebar' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Search sessions' })).not.toBeInTheDocument();
    const left = container.querySelector('.haru-agent-left-controls');
    expect(left).not.toBeNull();

    const spacer = container.querySelector('.haru-topbar-spacer');
    const right = container.querySelector('.haru-agent-right-controls');
    expect(spacer).toBeInTheDocument();
    expect(spacer).toHaveAttribute('data-tauri-drag-region');
    expect(right).toBeInTheDocument();
    expect(right).toHaveClass('haru-no-drag');

    // Left controls, drag spacer, right controls.
    expect(Array.from(menubar.children)).toEqual([left, spacer, right]);

    const windowControls = container.querySelector('.haru-window-controls');
    expect(right?.contains(windowControls)).toBe(true);
    expect(screen.getByRole('button', { name: 'Minimize' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Maximize' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Close' })).toBeInTheDocument();
  });

  it('renders no chrome element at narrow widths, only the floating toggle and drag strip', async () => {
    setViewport(390);
    const user = userEvent.setup();
    const { container } = render(<Chrome />);

    // The menubar (and any `.is-narrow` wrapper) is gone entirely.
    expect(container.querySelector('.haru-agent-menubar')).toBeNull();
    expect(container.querySelector('.haru-agent-chrome')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Home' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Minimize' })).toBeNull();

    // The borderless window stays draggable via the invisible strip.
    const strip = container.querySelector('.haru-agent-narrow-drag-strip');
    expect(strip).not.toBeNull();
    expect(strip).toHaveAttribute('data-tauri-drag-region');

    const toggle = screen.getByRole('button', { name: 'Open sidebar' });
    expect(toggle).toHaveClass('haru-agent-floating-rail-toggle');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);
    expect(screen.getByRole('button', { name: 'Close sidebar' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    await user.click(screen.getByRole('button', { name: 'Close sidebar' }));
    expect(screen.getByRole('button', { name: 'Open sidebar' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );
  });

  it('focuses the controls in header order', async () => {
    const user = userEvent.setup();
    render(<Chrome />);

    const expected = ['Hide sidebar', 'Minimize', 'Maximize', 'Close'];
    for (const label of expected) {
      await user.tab();
      expect(document.activeElement).toBe(screen.getByRole('button', { name: label }));
    }
  });

  it('keeps the Ctrl+N shortcut going home and focusing the composer', () => {
    render(<Chrome />);

    fireEvent.keyDown(document, { key: 'n', ctrlKey: true });

    expect(useAgentWindowStore.getState()).toMatchObject({
      view: 'home',
      composerFocusTick: 1,
    });
  });
});
