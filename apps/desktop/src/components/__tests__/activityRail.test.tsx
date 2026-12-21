/**
 * Contract guard for the ~60px activity rail (`layouts/workspace/LeftSidebar.tsx`).
 *
 * The rail is the chrome surface a keyboard user reaches first, so its labels,
 * pressed state and geometry are asserted here rather than left to review. The
 * geometry claims are checked against the stylesheet, not the DOM: jsdom has no
 * layout engine, so `getComputedStyle` cannot answer "is the rail 60px wide".
 * Sizes are resolved against the app's 14px default root, which is what the
 * user actually sees before touching the font-size setting.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { tokensCss } from '../../packages/ui/tokens/__tests__/tokenSource';
import workspaceCss from '../../styles/workspace.css?raw';

const h = vi.hoisted(() => {
  const state = {
    terminalVisible: false,
    setTerminalVisible: () => {},
    rightPanelOpen: true,
    setRightPanelOpen: () => {},
    dirtyFiles: [] as string[],
    shortcuts: {
      toggleFileTree: 'ctrl+f',
      toggleGit: 'ctrl+g',
      toggleTerminal: 'ctrl+`',
      toggleRightPanel: 'ctrl+alt+c',
    },
  };
  const useStore = (selector?: (s: typeof state) => unknown) => (selector ? selector(state) : state);
  return { state, useStore };
});

vi.mock('../../store', () => ({ useStore: h.useStore }));

import LeftSidebar, { type SidebarItem } from '../../layouts/workspace/LeftSidebar';

function railRule(): string {
  const body = workspaceCss.match(/\.haru-sidebar\s*\{([^}]*)\}/)?.[1];
  expect(body, 'the .haru-sidebar rule is missing').toBeDefined();
  return body as string;
}

function itemRule(): string {
  const body = workspaceCss.match(/\.haru-sidebar-item\s*\{([^}]*)\}/)?.[1];
  expect(body, 'the .haru-sidebar-item rule is missing').toBeDefined();
  return body as string;
}

function px(rem: string): number {
  // The app sets the root to 14px by default; using 16 here made this test claim
  // a 48px rail while the shipped UI rendered it at 42px.
  return Number(rem.replace('rem', '')) * 14;
}

beforeEach(() => {
  h.state.terminalVisible = false;
  h.state.rightPanelOpen = true;
  h.state.dirtyFiles = [];
});

describe('activity rail - accessibility', () => {
  it('labels every rail button and exposes its pressed state', () => {
    render(<LeftSidebar active="git" onSelect={() => {}} onOpenSettings={() => {}} />);
    const buttons = screen.getAllByRole('button');
    // The minimal rail: files · git · settings. Nothing else.
    expect(buttons.map((b) => b.getAttribute('aria-label'))).toEqual([
      'Explore files',
      'Git changes',
      'Settings',
    ]);
    expect(buttons).toHaveLength(3);
    for (const button of buttons) {
      expect(button.getAttribute('aria-label'), button.outerHTML).toBeTruthy();
      expect(button.getAttribute('aria-pressed'), button.outerHTML).toBeTruthy();
      expect(['true', 'false']).toContain(button.getAttribute('aria-pressed'));
    }
  });

  it('marks exactly the active view as pressed', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} />);
    expect(screen.getByLabelText('Explore files').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByLabelText('Git changes').getAttribute('aria-pressed')).toBe('false');
  });

  it('keeps Settings as the last rail item and drops the chat/terminal toggles', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} onOpenSettings={() => {}} />);
    const buttons = screen.getAllByRole('button');
    expect(buttons[buttons.length - 1].getAttribute('aria-label')).toBe('Settings');
    expect(screen.queryByLabelText('Show terminal')).toBeNull();
    expect(screen.queryByLabelText('Close chat with Haru')).toBeNull();
  });

  it('opens Settings from its rail item', () => {
    let opened = 0;
    render(
      <LeftSidebar
        active="files"
        onSelect={() => {}}
        onOpenSettings={() => {
          opened += 1;
        }}
      />,
    );
    screen.getByRole('button', { name: 'Settings' }).click();
    expect(opened).toBe(1);
  });

  it('names the rail and has no profile control', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} onOpenSettings={() => {}} />);
    expect(screen.getByRole('navigation', { name: 'Activity rail' })).toBeTruthy();
    expect(screen.queryByRole('img', { name: 'Local profile' })).toBeNull();
  });

  it('has no Agent, Memory, History, Artifacts or More-views rail entries', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} onOpenSettings={() => {}} />);
    // Removed from the rail only: the views stay reachable through commands and
    // shortcuts, so `SidebarItem` keeps their ids - the rail just stops
    // spending its whole height on destinations.
    expect(screen.queryByLabelText('Agent window')).toBeNull();
    expect(screen.queryByLabelText('Memory & knowledge')).toBeNull();
    expect(screen.queryByLabelText('Message history')).toBeNull();
    expect(screen.queryByLabelText('Artifacts')).toBeNull();
    expect(screen.queryByLabelText('More views')).toBeNull();
    expect(screen.queryByRole('menu', { name: 'More views' })).toBeNull();
    expect(screen.queryByRole('img', { name: 'Aleph' })).toBeNull();
  });

  it('renders exactly Files and Git when no settings handler is given', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} />);
    expect(screen.getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual([
      'Explore files',
      'Git changes',
    ]);
    expect(screen.queryByLabelText('Run & Debug')).toBeNull();
  });

  it('opens the view a rail button selects', () => {
    const picked: SidebarItem[] = [];
    render(<LeftSidebar active="files" onSelect={(item) => picked.push(item)} />);
    screen.getByLabelText('Git changes').click();
    screen.getByLabelText('Explore files').click();
    expect(picked).toEqual(['git', 'files']);
  });
});

/**
 * The rail is icon-only, so the keyboard and the tooltip are the only way its
 * contents can be read. Both are CSS- or DOM-shaped facts that a screenshot
 * cannot settle, which is why they live here.
 */
describe('activity rail - keyboard', () => {
  it('walks the views with the arrow keys and wraps at both ends', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} />);
    const files = screen.getByLabelText('Explore files');
    const git = screen.getByLabelText('Git changes');

    files.focus();
    expect(document.activeElement).toBe(files);
    fireEvent.keyDown(files, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(git);
    // Down from the last view wraps back to the first.
    fireEvent.keyDown(git, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(files);
    // Up from the first view wraps to the last.
    fireEvent.keyDown(files, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(git);
  });

  it('jumps to either end with Home and End', () => {
    render(<LeftSidebar active="git" onSelect={() => {}} />);
    const files = screen.getByLabelText('Explore files');
    const git = screen.getByLabelText('Git changes');
    files.focus();
    fireEvent.keyDown(files, { key: 'End' });
    expect(document.activeElement).toBe(git);
    fireEvent.keyDown(git, { key: 'Home' });
    expect(document.activeElement).toBe(files);
  });

  it('keeps one tab stop per group, parked on the pressed item', () => {
    render(<LeftSidebar active="git" onSelect={() => {}} onOpenSettings={() => {}} />);
    const tabbable = screen.getAllByRole('button').filter((b) => b.getAttribute('tabindex') === '0');
    // Two toolbars, so two stops in the tab order - Tab leaves the rail instead
    // of walking the icons - and the views one sits on the open view.
    expect(tabbable).toHaveLength(2);
    expect(tabbable[0].getAttribute('aria-label')).toBe('Git changes');
  });

  it('moves the tab stop to whichever view was opened', () => {
    const { rerender } = render(<LeftSidebar active="files" onSelect={() => {}} />);
    expect(screen.getByLabelText('Explore files').getAttribute('tabindex')).toBe('0');
    rerender(<LeftSidebar active="git" onSelect={() => {}} />);
    expect(screen.getByLabelText('Git changes').getAttribute('tabindex')).toBe('0');
    expect(screen.getByLabelText('Explore files').getAttribute('tabindex')).toBe('-1');
  });
});

describe('activity rail - tooltip and count', () => {
  it('gives every item a portal tooltip carrying the sentence it announces', () => {
    render(<LeftSidebar active="git" onSelect={() => {}} onOpenSettings={() => {}} />);
    for (const button of screen.getAllByRole('button')) {
      const label = button.getAttribute('aria-label') as string;
      fireEvent.mouseEnter(button);
      const tip = document.querySelector('.haru-sidebar-item-tooltip');
      expect(tip, `${label} has no tooltip`).toBeTruthy();
      expect(tip?.textContent?.startsWith(label), `${label}: ${tip?.textContent}`).toBe(true);
      // The tooltip is decoration: the name is already on the button, so a
      // screen reader must not hear it twice.
      expect(tip?.getAttribute('aria-hidden')).toBe('true');
      // It must live outside the rail's clipping ancestors.
      expect(tip?.parentElement).toBe(document.body);
      fireEvent.mouseLeave(button);
    }
  });

  it('quotes the chord the user actually has, not a hardcoded one', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} onOpenSettings={() => {}} />);
    const files = screen.getByLabelText('Explore files');
    fireEvent.mouseEnter(files);
    const hint = document.querySelector('.haru-sidebar-item-tooltip .haru-kbd');
    expect(hint?.textContent).toBe('Ctrl F');
    fireEvent.mouseLeave(files);
    // An item with no binding quotes nothing rather than inventing one.
    fireEvent.mouseEnter(screen.getByLabelText('Settings'));
    expect(document.querySelector('.haru-sidebar-item-tooltip .haru-kbd')).toBeNull();
  });

  it('portals the tooltip on pointer hover AND on keyboard focus', () => {
    render(<LeftSidebar active="files" onSelect={() => {}} />);
    const files = screen.getByLabelText('Explore files');
    fireEvent.mouseEnter(files);
    expect(document.querySelector('.haru-sidebar-item-tooltip')).toBeTruthy();
    fireEvent.mouseLeave(files);
    expect(document.querySelector('.haru-sidebar-item-tooltip')).toBeNull();

    fireEvent.focus(files);
    expect(document.querySelector('.haru-sidebar-item-tooltip')).toBeTruthy();
    fireEvent.blur(files);
    expect(document.querySelector('.haru-sidebar-item-tooltip')).toBeNull();

    // The portal is fixed and above every shell pane, so no ancestor clip can
    // swallow it.
    const rule = workspaceCss.match(/^\.haru-sidebar-item-tooltip\s*\{([^}]*)\}/m)?.[1] ?? '';
    expect(rule, 'the tooltip rule is missing').toMatch(/position:\s*fixed/);
    expect(rule).toMatch(/z-index:\s*1000/);
  });

  it('badges the unsaved buffers on the files item, and nothing when there are none', () => {
    const { rerender } = render(<LeftSidebar active="files" onSelect={() => {}} />);
    expect(screen.getByLabelText('Explore files').querySelector('.haru-sidebar-item-badge')).toBeNull();

    h.state.dirtyFiles = ['C:/proj/a.ts', 'C:/proj/b.ts'];
    rerender(<LeftSidebar active="files" onSelect={() => {}} />);
    const badge = screen.getByLabelText('Explore files').querySelector('.haru-sidebar-item-badge');
    expect(badge?.textContent).toBe('2');
    expect(badge?.getAttribute('title')).toBe('2 unsaved files');
    // A number the user cannot explain is noise, so only the files item has one.
    expect(screen.getByLabelText('Git changes').querySelector('.haru-sidebar-item-badge')).toBeNull();
  });
});

describe('activity rail - geometry', () => {
  it('is a ~60px rail at the default text scale and cannot be squeezed', () => {
    const token = tokensCss.match(/--rail-w:\s*([\d.]+rem)/)?.[1];
    expect(token, '--rail-w is missing from tokens.css').toBeDefined();
    expect(px(token as string)).toBe(59.5);

    const rule = railRule();
    // flex: 0 0 <basis> pins the basis and sets flex-shrink to 0, so a narrow
    // window or a fat neighbour can never compress the rail.
    expect(rule).toMatch(/flex:\s*0 0 var\(--rail-w\)/);
    expect(rule).toMatch(/min-width:\s*var\(--rail-w\)/);
    expect(rule).toMatch(/max-width:\s*var\(--rail-w\)/);
  });

  it('centres its icons in a flat shell column, not a floating card', () => {
    const rule = railRule();
    expect(rule).toMatch(/align-items:\s*center/);
    expect(rule).toMatch(/padding:\s*0\.5rem\s+0/);
    // The agent rail is flat against the shell; the IDE must not paint a
    // second inset pill or ring around the same icon column.
    expect(workspaceCss).not.toMatch(/\.haru-sidebar::before\s*\{/);
    expect(rule).toMatch(/box-shadow:\s*none/);
    expect(itemRule()).toMatch(/width:\s*var\(--rail-item\)/);
    expect(itemRule()).toMatch(/height:\s*var\(--rail-item\)/);
    expect(itemRule()).toMatch(/border-radius:\s*999px/);
    expect(px(tokenOf('--rail-w'))).toBe(59.5);
    expect(px(tokenOf('--rail-item'))).toBe(38.5);
  });

  it('paints hover as an alpha overlay, never a border', () => {
    const hover = workspaceCss.match(/\.haru-sidebar-item:hover\s*\{([^}]*)\}/)?.[1];
    expect(hover, 'the rail hover rule is missing').toBeDefined();
    expect(hover).toMatch(/background:\s*var\(--overlay-hover\)/);
    expect(hover).not.toMatch(/border/);
    expect(hover).not.toMatch(/box-shadow/);
    expect(hover).not.toMatch(/outline/);
    // The base item must not paint a border either, or hover would be the odd
    // one out. `border-radius` is a shape, so only the paint properties count.
    for (const paint of itemRule().match(
      /border(?:-(?:top|right|bottom|left))?(?:-width|-color|-style)?\s*:\s*[^;]+/g,
    ) ?? []) {
      expect(paint, paint).toMatch(/:\s*(none|0)\b/);
    }
    // Focus is an outline, per the shell's focus-ring rule.
    expect(workspaceCss).toMatch(/:focus-visible\s*\{[^}]*outline:\s*2px solid var\(--accent\)/);
  });

  it('paints the open view as one quiet disc, and clears it when collapsed', () => {
    const active = workspaceCss.match(/\.haru-sidebar-item\.active\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(active, 'the active rail rule is missing').toMatch(
      /background:\s*color-mix\(in srgb, var\(--text-main\) 18%/,
    );
    expect(active).toMatch(/box-shadow:\s*none/);
    // The old hanging accent bar caused the rail icons to look off-axis.
    expect(workspaceCss).not.toMatch(/\.haru-sidebar-item\.active::before/);

    render(<LeftSidebar active={null} onSelect={() => {}} />);
    expect(screen.getByLabelText('Explore files').getAttribute('aria-pressed')).toBe('false');
  });

  it('gives pressed titlebar toggles a tint and underline', () => {
    const pressed = workspaceCss.match(/\.haru-titlebar-toggle\[aria-pressed='true'\]\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(pressed, 'the pressed titlebar toggle rule is missing').toMatch(/background:\s*color-mix/);
    expect(pressed).toMatch(/color:\s*var\(--accent\)/);
    expect(pressed).not.toMatch(/box-shadow/);
    expect(workspaceCss).toMatch(
      /\.haru-titlebar-toggle\[aria-pressed='true'\]::after\s*\{[^}]*background:\s*var\(--accent\)/,
    );
  });
});

function tokenOf(name: string): string {
  return tokensCss.match(new RegExp(`${name}:\\s*([\\d.]+rem)`))?.[1] ?? '';
}
