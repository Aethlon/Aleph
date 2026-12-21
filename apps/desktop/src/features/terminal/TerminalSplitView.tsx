// TerminalSplitView - renders the terminal split TREE.
//
// The shape of a split is a binary tree (`features/terminal/splitLayout.ts`),
// not a list of columns:
//
//   'row'  children sit side by side   ? split RIGHT
//   'col'  children are stacked        ? split DOWN
//
// Every group is a real `ResizablePanelGroup` from `components/ui/resizable`, so
// each seam in the tree is draggable along that group's own direction and the
// handles get the borderless hover treatment the style guide asks for (§3: use
// the wrapper, never `Group/Panel/Separator` directly).
//
// Pane ownership:
//   * the PRIMARY leaf is the existing `TerminalPanel` — it keeps the tab strip
//     and the active-tab machinery, so tab persistence is untouched;
//   * every other leaf is a bare `TerminalInstance` with its own PTY, keyed by
//     the pane id. The record list (`terminalSplitPanes`) holds the shell
//     choice; the PTY lives and dies with the leaf.
//   * a PTY cannot survive the app, so hydration always creates FRESH shells —
//     see `hydrateTerminalSplitLayout`. Nothing here claims otherwise.
//
// Drag: the library drives the DOM itself during a pointer move, so the tree is
// written back only from `onLayoutChanged` (pointer released). Re-rendering per
// pointer event would re-render every live xterm for nothing.
import { memo, useCallback, useEffect, useState, type ReactNode } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  BugIcon as Bug01Icon,
  ColumnsIcon as LayoutTwoColumnIcon,
  RowsIcon as LayoutTwoRowIcon,
  SlidersHorizontalIcon,
  TerminalIcon,
  ArrowsInSimpleIcon,
} from '@phosphor-icons/react';
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from '../../components/ui/resizable';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { TerminalInstance, clearStoredTerminal } from './TerminalInstance';
import { TerminalPanel } from './TerminalPanel';
import {
  MAX_TERMINAL_PANES,
  PRIMARY_PANE_ID,
  paneCount,
  type SplitDirection,
  type TerminalLeaf,
  type TerminalNode,
  type TerminalSplit,
} from './splitLayout';
import {
  closeTerminalSplitPaneById,
  collapseAllTerminalSplitPanes,
  evenOutTerminalSplitGroup,
  getTerminalFocusPane,
  getTerminalSplitLayout,
  hydrateTerminalSplitLayout,
  resizeTerminalSplitLayout,
  setTerminalFocusPane,
  splitTerminalPane,
  subscribeTerminalSplitLayout,
} from '../../store/terminalStore';
import { runningCommandFor, subscribeRunningCommands } from './shellIntegration';
import { debugLinkForTab, subscribeDebugLinks } from './runHandoff';

/**
 * Smallest pane, in px, that a drag may leave behind.
 *
 * Percentages cannot be used here: a stacked group inside the dock's 100px
 * floor would make 8% an 8px sliver with no clickable header. Pixels keep the
 * pane's own close/split controls reachable even in a cramped layout.
 */
const MIN_PANE_PX_HORIZONTAL = 60;
const MIN_PANE_PX_VERTICAL = 26;

/** Detail carried by the `haru:terminal-pane-menu` event. */
export interface TerminalPaneMenuDetail {
  paneId: string;
  x: number;
  y: number;
  text: string;
}

/**
 * Fired by a pane shell's right-click handler; `TerminalPanel` owns the menu
 * and listens for this, so every pane - primary and secondary alike - reaches
 * the same menu with the pane that was actually clicked as the split target.
 */
export const PANE_MENU_EVENT = 'haru:terminal-pane-menu';

/** react-resizable-panels panel id for the child at `path`. Unique per group. */
function childKey(path: number[]): string {
  return `p${path.join('-')}`;
}

export const TerminalSplitView = memo(function TerminalSplitView({ isActive }: { isActive?: boolean }) {
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  // The tree deliberately lives at module level (not in the store) so the split
  // actions can be unit-tested against a bare store. This mirrors it into state
  // so a mutation re-renders exactly this view - the store subscribers (the tab
  // strip's split buttons) do the same.
  const [tree, setTree] = useState<TerminalNode>(() => getTerminalSplitLayout());
  // A focus change does not change the tree, so the mirrored tree value is
  // identical and React would skip the render. This nonce is what makes the
  // accent ring follow the pane the user actually clicked.
  const [, setFocusNonce] = useState(0);
  useEffect(
    () => subscribeTerminalSplitLayout(() => {
      setTree(getTerminalSplitLayout());
      setFocusNonce((n) => n + 1);
    }),
    [],
  );

  useEffect(() => {
    // One reconciliation of three sources that have to agree before the first
    // PTY is spawned: the persisted tree, the persisted pane COUNT, and the
    // (never-persisted) pane records. Fresh shells, always.
    hydrateTerminalSplitLayout();
  }, []);

  const split = useCallback(
    (paneId: string, direction: SplitDirection) => {
      const lastShell = projectPath
        ? useStore.getState().lastShellsByProject[projectPath]
        : undefined;
      splitTerminalPane(paneId, direction, lastShell);
    },
    [projectPath],
  );

  const closePane = useCallback((paneId: string) => {
    if (paneId === PRIMARY_PANE_ID) return;
    // Drop the pane's own scrollback/pty keys so a pane id can never be reused
    // with a dead shell's history behind it.
    clearStoredTerminal(`split-${paneId}`);
    closeTerminalSplitPaneById(paneId);
  }, []);

  if (paneCount(tree) <= 1) {
    // Single pane: no group, no handle, no re-render cost. The primary pane is
    // still the owner of the context menu and the tab strip.
    return (
      <div className="terminal-split-view" data-split-panes={1}>
        <TerminalPanel isActive={isActive} />
      </div>
    );
  }

  const ctx: LeafContext = {
    projectPath,
    isActive: Boolean(isActive),
    focusPane: getTerminalFocusPane(),
    split,
    closePane,
  };

  return (
    <div className="terminal-split-view" data-split-panes={paneCount(tree)}>
      {renderNode(tree, [], ctx)}
    </div>
  );
});

interface LeafContext {
  projectPath?: string;
  isActive: boolean;
  focusPane: string;
  split: (paneId: string, direction: SplitDirection) => void;
  closePane: (paneId: string) => void;
}

function renderNode(node: TerminalNode, path: number[], ctx: LeafContext): ReactNode {
  if (node.kind === 'leaf') {
    return <PaneShell key={childKey(path)} leaf={node} ctx={ctx} />;
  }
  return <SplitGroup key={childKey(path)} group={node} path={path} ctx={ctx} />;
}

/**
 * `row` = children side by side, so the group (and its handle) is HORIZONTAL;
 * `col` = children stacked, so it is VERTICAL. react-resizable-panels names the
 * axis by the direction the children are laid out along, which is the same
 * thing here - one translation, kept in one place so the two can't drift.
 */
export function groupOrientation(direction: SplitDirection): 'horizontal' | 'vertical' {
  return direction === 'row' ? 'horizontal' : 'vertical';
}

/**
 * A `row` group lays children out left-to-right, so its handle is a column
 * divider; a `col` group stacks them, so its handle is a row divider. The
 * wrapper's `orientation` prop already names the divider axis, so it is passed
 * straight through from the group's own direction.
 */
function SplitGroup({ group, path, ctx }: { group: TerminalSplit; path: number[]; ctx: LeafContext }) {
  const orientation = groupOrientation(group.direction);
  const minSize = group.direction === 'col' ? MIN_PANE_PX_VERTICAL : MIN_PANE_PX_HORIZONTAL;
  const items: ReactNode[] = [];
  group.children.forEach((child, i) => {
    const childPath = [...path, i];
    items.push(
      <ResizablePanel
        key={childKey(childPath)}
        defaultSize={`${group.sizes[i] ?? 100 / group.children.length}%`}
        minSize={minSize}
        style={{ display: 'flex', flexDirection: 'column', overflow: 'hidden' }}
      >
        {renderNode(child, childPath, ctx)}
      </ResizablePanel>,
    );
    if (i < group.children.length - 1) {
      items.push(
        <ResizableHandle key={`${childKey(childPath)}-sep`} orientation={orientation} />,
      );
    }
  });

  return (
    <ResizablePanelGroup
      orientation={orientation}
      defaultLayout={sizesToLayout(group, path)}
      onLayoutChanged={(layout) => {
        // `defaultLayout` is keyed by panel id; the tree stores percentages in
        // child order, so this is the conversion the model needs.
        const sizes = group.children.map((_, i) => layout[childKey([...path, i])]);
        resizeTerminalSplitLayout(path, sizes);
      }}
      style={{ width: '100%', height: '100%' }}
    >
      {items}
    </ResizablePanelGroup>
  );
}

/** The `{panelId: percent}` map `defaultLayout` expects. */
export function sizesToLayout(group: TerminalSplit, path: number[]): Record<string, number> {
  const layout: Record<string, number> = {};
  group.children.forEach((_, i) => {
    layout[childKey([...path, i])] = group.sizes[i] ?? 100 / group.children.length;
  });
  return layout;
}

/** Reverse of `sizesToLayout` — what a reported layout means in child order. */
export function layoutToSizes(
  layout: Record<string, number>,
  path: number[],
  count: number,
): number[] {
  return Array.from({ length: count }, (_, i) => layout[childKey([...path, i])] ?? 0);
}

function PaneShell({ leaf, ctx }: { leaf: TerminalLeaf; ctx: LeafContext }) {
  const { paneId } = leaf;
  const focused = ctx.focusPane === paneId;
  const isPrimary = paneId === PRIMARY_PANE_ID;
  const paneRecord = useStore((s) => s.terminalSplitPanes.find((p) => p.id === paneId));
  const atCap = paneCount(getTerminalSplitLayout()) >= MAX_TERMINAL_PANES;

  const openMenu = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setTerminalFocusPane(paneId);
      window.dispatchEvent(
        new CustomEvent<TerminalPaneMenuDetail>(PANE_MENU_EVENT, {
          detail: {
            paneId,
            x: e.clientX,
            y: e.clientY,
            text: window.getSelection()?.toString() || '',
          },
        }),
      );
    },
    [paneId],
  );

  return (
    <div
      className={`terminal-pane${focused ? ' focused' : ''}`}
      data-pane-id={paneId}
      style={{
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
        minHeight: 0,
        width: '100%',
        height: '100%',
      }}
      onContextMenu={openMenu}
      onMouseDown={() => setTerminalFocusPane(paneId)}
    >
      {isPrimary ? (
        <TerminalPanel isActive={ctx.isActive} />
      ) : (
        <>
          <PaneHeader
            paneId={paneId}
            shell={paneRecord?.shell}
            focused={focused}
            atCap={atCap}
            onSplitRight={() => ctx.split(paneId, 'row')}
            onSplitDown={() => ctx.split(paneId, 'col')}
            onClose={() => ctx.closePane(paneId)}
            onCollapseAll={collapseAllTerminalSplitPanes}
          />
          <div style={{ flex: 1, minHeight: 0, minWidth: 0 }}>
            <TerminalInstance
              tabId={`split-${paneId}`}
              // Split panes are visible together, so the whole view's active
              // flag is what decides whether they may spawn.
              active={ctx.isActive}
              cwd={ctx.projectPath}
              shell={paneRecord?.shell}
              projectPath={ctx.projectPath}
            />
          </div>
        </>
      )}
    </div>
  );
}

function PaneHeader({
  paneId,
  shell,
  focused,
  atCap,
  onSplitRight,
  onSplitDown,
  onClose,
  onCollapseAll,
}: {
  paneId: string;
  shell?: string;
  focused: boolean;
  atCap: boolean;
  onSplitRight: () => void;
  onSplitDown: () => void;
  onClose: () => void;
  onCollapseAll: () => void;
}) {
  const label = shell ? shell.replace(/\\/g, '/').split('/').pop() || shell : 'default shell';
  return (
    <div className="terminal-pane-header">
      <span style={{ display: 'flex', color: 'var(--text-faint)', flex: '0 0 auto' }}>
        <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.6} color="currentColor" />
      </span>
      <span
        title={`Pane ${paneId}${shell ? ` · ${shell}` : ''}`}
        style={{
          flex: 1,
          minWidth: 0,
          overflow: 'hidden',
          textOverflow: 'ellipsis',
          whiteSpace: 'nowrap',
          fontFamily: 'var(--font-mono)',
          fontSize: 'var(--font-2xs)',
          color: focused ? 'var(--text-main)' : 'var(--text-dim)',
        }}
      >
        {label}
      </span>
      <PaneStatus paneId={paneId} />
      <HeaderButton
        title={atCap ? 'Split limit reached' : 'Split this pane to the right'}
        disabled={atCap}
        onClick={onSplitRight}
      >
        <PhosphorIcon icon={LayoutTwoColumnIcon} size={12} strokeWidth={1.6} color="currentColor" />
      </HeaderButton>
      <HeaderButton
        title={atCap ? 'Split limit reached' : 'Split this pane below'}
        disabled={atCap}
        onClick={onSplitDown}
      >
        <PhosphorIcon icon={LayoutTwoRowIcon} size={12} strokeWidth={1.6} color="currentColor" />
      </HeaderButton>
      <HeaderButton
        title="Give the panes in this group an equal share"
        onClick={() => evenOutTerminalSplitGroup(paneId)}
      >
        <PhosphorIcon icon={SlidersHorizontalIcon} size={12} strokeWidth={1.6} color="currentColor" />
      </HeaderButton>
      <HeaderButton title="Close every split" onClick={onCollapseAll}>
        <PhosphorIcon icon={ArrowsInSimpleIcon} size={13} strokeWidth={1.7} color="currentColor" />
      </HeaderButton>
      <HeaderButton title="Close this pane" onClick={onClose}>
        <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.8} color="currentColor" />
      </HeaderButton>
    </div>
  );
}

/**
 * What this pane is doing, in the header, from data the pane itself cannot
 * render: the command OSC 133 reported (`C` mark) and any debug session that
 * matched to it. Both are MUTED and both disappear when they stop being true -
 * a stale "running" line in a header is worse than no line at all.
 */
function PaneStatus({ paneId }: { paneId: string }) {
  const [, force] = useState(0);
  useEffect(() => {
    // React 19 accepts a single cleanup function, not an array of them, so the
    // two subscriptions are composed here rather than returned as a tuple.
    const offCommands = subscribeRunningCommands(() => force((n) => n + 1));
    const offLinks = subscribeDebugLinks(() => force((n) => n + 1));
    return () => {
      offCommands();
      offLinks();
    };
  }, []);

  const command = runningCommandFor(`split-${paneId}`);
  const link = debugLinkForTab(`split-${paneId}`);
  if (!command && !link) return null;

  return (
    <>
      {link ? (
        <span
          title={`${link.name} — ${link.status} — ${link.program}`}
          className="terminal-pane-status"
          style={{ color: 'var(--text-faint)' }}
        >
          <PhosphorIcon icon={Bug01Icon} size={11} strokeWidth={1.7} color="currentColor" />
          {link.status}
        </span>
      ) : null}
      {command ? (
        <span title={`Running: ${command}`} className="terminal-pane-status">
          {command}
        </span>
      ) : null}
    </>
  );
}

function HeaderButton({
  title,
  onClick,
  disabled,
  children,
}: {
  title: string;
  onClick: () => void;
  disabled?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        onClick();
      }}
      disabled={disabled}
      title={title}
      aria-label={title}
      className="terminal-pane-header-btn"
    >
      {children}
    </button>
  );
}

export default TerminalSplitView;
