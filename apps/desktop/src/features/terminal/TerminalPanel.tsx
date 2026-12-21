import { memo, useEffect, useMemo, useRef, useState, useCallback } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Loader } from '../../packages/motion';
import {
  PlusIcon as Add01Icon,
  WarningCircleIcon as AlertCircleIcon,
  XIcon as Cancel01Icon,
  TerminalIcon,
  ColumnsIcon as LayoutTwoColumnIcon,
  RowsIcon as LayoutTwoRowIcon,
  SlidersHorizontalIcon,
  CaretDownIcon as ChevronDownIcon,
  BugIcon as Bug01Icon,
  TrashIcon as Delete02Icon,
  MagnifyingGlassIcon as Search01Icon,
  CornersOutIcon as Maximize02Icon,
  CornersInIcon as Minimize02Icon,
  DotsThreeIcon as MoreIcon,
  GearSixIcon,
  ArrowsInSimpleIcon,
} from '@phosphor-icons/react';
import { terminalWrite } from '../../lib/api/sessions';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { detectAvailableShells } from '../../lib/api/system';
import { TerminalInstance, clearStoredTerminal } from './TerminalInstance';
import ContextMenu, { type ContextMenuPosition } from '../../components/ContextMenu';
import { PANE_MENU_EVENT, type TerminalPaneMenuDetail } from './TerminalSplitView';
import {
  MAX_TERMINAL_PANES,
  PRIMARY_PANE_ID,
  paneCount,
  type TerminalNode,
} from './splitLayout';
import {
  collapseAllTerminalSplitPanes,
  closeAllTerminalTabs,
  closeOtherTerminalTabs,
  closeTerminalSplitPaneById,
  evenOutTerminalSplitGroup,
  focusNextTerminalSplitPane,
  getTerminalFocusPane,
  getTerminalSplitLayout,
  persistTerminalTabCwd,
  persistTerminalTabGeometry,
  rebalanceTerminalSplitLayout,
  splitTerminalPane,
  subscribeTerminalSplitLayout,
} from '../../store/terminalStore';
import {
  hasStoredScrollback,
  isRestored,
  registerTerminalPty,
  restorationSummary,
  unregisterTerminalPty,
} from './sessionPersistence';
import { exitCodeLabel, runningCommandFor, subscribeRunningCommands } from './shellIntegration';
import { compactCwd, shellDisplayName, shouldBootstrapTerminal } from './terminalChrome';
import {
  debugLinkForTab,
  installRunHandoffListeners,
  runTaskInTerminal,
  subscribeDebugLinks,
} from './runHandoff';
import { envProfileToArray, loadEnvProfiles, profileCwd } from './envProfiles';
import { killTaskByKey } from './taskManager';
import { PALETTE_RUN_EVENT } from './TerminalCommandPalette';
import type { TerminalSettings } from '../../store/types';
import './terminal.css';

/** Global the editor actions / command palette poll for the live PTY id. */
type ActiveSessionWindow = Window & { __haruActiveSession?: string | null };

interface ShellProfile {
  name: string;
  path: string;
  available: boolean;
}

// Fetched lazily on first dropdown open, cached for the session.
let _shellProfilesPromise: Promise<ShellProfile[]> | null = null;
function fetchShellProfiles(): Promise<ShellProfile[]> {
  if (!_shellProfilesPromise) {
    _shellProfilesPromise = detectAvailableShells().catch(() => [] as ShellProfile[]);
  }
  return _shellProfilesPromise;
}

const isPathWithin = (path: string | undefined, root: string): boolean => {
  if (!path || !root) return true;
  const p = path.replace(/\\/g, '/');
  const r = root.replace(/\\/g, '/').replace(/\/$/, '');
  return p === r || p.startsWith(r + '/');
};

export type TerminalTabState = 'cold' | 'starting' | 'ready' | 'exited' | 'error';

function TerminalTabButton({
  tab,
  isActive,
  state,
  error,
  onActivate,
  onClose,
  onRename,
  onMove,
}: {
  tab: { id: string; title: string; cwd: string };
  isActive: boolean;
  /** Real PTY state, not a green dot that lies while the shell is dead. */
  state: TerminalTabState;
  /** Set when the tab's PTY never came up (quota exhausted, shell missing…). */
  error?: string;
  onActivate: () => void;
  onClose: () => void;
  onRename: (title: string) => void;
  /** Move selection along the strip with the arrow keys. */
  onMove: (delta: number) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [editValue, setEditValue] = useState(tab.title);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (editing) inputRef.current?.select();
  }, [editing]);

  const beginRename = () => {
    setEditValue(tab.title);
    setEditing(true);
  };

  const commitRename = () => {
    const trimmed = editValue.trim();
    if (trimmed && trimmed !== tab.title) onRename(trimmed);
    setEditing(false);
  };

  const stateTitle =
    state === 'error'
      ? `Shell failed to start${error ? ` — ${error}` : ''}`
      : state === 'exited'
        ? 'Shell exited (Restart available)'
        : state === 'cold'
          ? 'No shell yet — select this tab to start one'
          : state === 'starting'
            ? 'Starting shell…'
            : 'Shell running';

  return (
    <div
      className="terminal-tab"
      data-active={isActive || undefined}
      data-tab-id={tab.id}
      data-state={state}
      role="tab"
      aria-selected={isActive}
      // Roving tabindex: the tablist is one stop in the page's tab order, and
      // the arrow keys move between tabs from there.
      tabIndex={isActive ? 0 : -1}
      title={
        state === 'error'
          ? `Shell failed to start${error ? ` — ${error}` : ''}`
          : state === 'exited'
            ? `${tab.title} — shell exited (Restart available)`
            : tab.cwd
              ? `${tab.title} — ${tab.cwd}`
              : tab.title
      }
      onClick={onActivate}
      onDoubleClick={beginRename}
      onKeyDown={(e) => {
        if (editing) return;
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onActivate();
        } else if (e.key === 'F2') {
          e.preventDefault();
          beginRename();
        } else if (e.key === 'ArrowRight') {
          e.preventDefault();
          onMove(1);
        } else if (e.key === 'ArrowLeft') {
          e.preventDefault();
          onMove(-1);
        }
      }}
    >
      <PhosphorIcon
        icon={TerminalIcon}
        size={12}
        strokeWidth={1.6}
        color="currentColor"
        className="terminal-tab-icon"
      />
      <span className="terminal-tab-dot" data-state={state} title={stateTitle} aria-label={stateTitle} />
      {editing ? (
        <input
          ref={inputRef}
          value={editValue}
          onChange={(e) => setEditValue(e.target.value)}
          onBlur={commitRename}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === 'Enter') commitRename();
            if (e.key === 'Escape') setEditing(false);
          }}
          onClick={(e) => e.stopPropagation()}
          className="terminal-tab-rename"
          aria-label={`Rename ${tab.title}`}
        />
      ) : (
        <span className="terminal-tab-label">{tab.title}</span>
      )}
      <button
        type="button"
        className="terminal-tab-close"
        aria-label={`Close ${tab.title}`}
        tabIndex={-1}
        onClick={(e) => {
          e.stopPropagation();
          onClose();
        }}
      >
        <PhosphorIcon icon={Cancel01Icon} size={10} strokeWidth={1.8} />
      </button>
    </div>
  );
}

/** Everything that no longer fits in the compact strip, without losing access
 *  to it when the dock is narrow. One menu, one row per real action. */
function TerminalActionsMenu({
  hasSplits,
  canClosePane,
  isFullscreen,
  onNewTerminal,
  onOpenShellMenu,
  onSearch,
  onClear,
  onEvenOut,
  onToggleFullscreen,
  onSettings,
  onCloseTerminal,
  onCloseOtherTerminals,
  onCloseAllTerminals,
  hasOtherTerminals,
  onClosePane,
  onCloseAllSplits,
}: {
  hasSplits: boolean;
  hasOtherTerminals: boolean;
  canClosePane: boolean;
  isFullscreen: boolean;
  onNewTerminal: () => void;
  onOpenShellMenu: () => void;
  onSearch: () => void;
  onClear: () => void;
  onEvenOut: () => void;
  onToggleFullscreen: () => void;
  onSettings: () => void;
  onCloseTerminal: () => void;
  onCloseOtherTerminals: () => void;
  onCloseAllTerminals: () => void;
  onClosePane: () => void;
  onCloseAllSplits: () => void;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  const item = (icon: typeof TerminalIcon, label: string, action: () => void) => (
    <button
      type="button"
      role="menuitem"
      className="terminal-menu-item"
      onClick={() => {
        setOpen(false);
        action();
      }}
    >
      <PhosphorIcon icon={icon} size={13} strokeWidth={1.6} color="currentColor" />
      <span>{label}</span>
    </button>
  );

  return (
    <div className="terminal-more" ref={ref}>
      <button
        type="button"
        className="terminal-icon-btn"
        title="More terminal actions"
        aria-label="More terminal actions"
        aria-haspopup="menu"
        aria-expanded={open}
        data-on={open || undefined}
        onClick={() => setOpen((v) => !v)}
      >
        <PhosphorIcon icon={MoreIcon} size={15} strokeWidth={1.8} />
      </button>
      {open ? (
        <div className="terminal-menu" role="menu" aria-label="Terminal actions">
          {item(Add01Icon, 'New terminal', onNewTerminal)}
          {item(ChevronDownIcon, 'Open with a specific shell…', onOpenShellMenu)}
          <div className="terminal-menu-sep" role="separator" />
          {item(Search01Icon, 'Find in terminal', onSearch)}
          {item(Delete02Icon, 'Clear terminal', onClear)}
          {hasSplits ? item(SlidersHorizontalIcon, 'Even out panes', onEvenOut) : null}
          {item(isFullscreen ? Minimize02Icon : Maximize02Icon, isFullscreen ? 'Restore terminal' : 'Maximize terminal', onToggleFullscreen)}
          {item(GearSixIcon, 'Terminal settings', onSettings)}
          <div className="terminal-menu-sep" role="separator" />
          {item(Cancel01Icon, 'Close terminal', onCloseTerminal)}
          {hasOtherTerminals ? item(Cancel01Icon, 'Close other terminals', onCloseOtherTerminals) : null}
          {item(Delete02Icon, 'Close all terminals', onCloseAllTerminals)}
          {canClosePane ? item(Cancel01Icon, 'Close this pane', onClosePane) : null}
          {hasSplits ? item(ArrowsInSimpleIcon, 'Close every split', onCloseAllSplits) : null}
        </div>
      ) : null}
    </div>
  );
}


function SettingsDropdown({
  settings,
  onUpdate,
  onClose,
}: {
  settings: TerminalSettings;
  onUpdate: (p: Partial<TerminalSettings>) => void;
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    document.addEventListener('mousedown', handler);
    return () => document.removeEventListener('mousedown', handler);
  }, [onClose]);

  return (
    <div
      ref={ref}
      className="terminal-popover terminal-settings-popover"
      onMouseDown={(e) => e.stopPropagation()}
    >
      <div style={{ fontWeight: 600, color: 'var(--text-main)', marginBottom: 4 }}>Terminal config</div>

      <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', color: 'var(--text-dim)' }}>
        Font
        <select
          value={settings.font_family}
          onChange={(e) => onUpdate({ font_family: e.target.value })}
          style={{ ...selectStyle, width: 150 }}
        >
          <option value="'JetBrains Mono', 'Cascadia Code', monospace">JetBrains Mono</option>
          <option value="'Cascadia Code', 'JetBrains Mono', monospace">Cascadia Code</option>
          <option value="'Fira Code', monospace">Fira Code</option>
          <option value="monospace">Default</option>
        </select>
      </label>

      <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', color: 'var(--text-dim)' }}>
        Font Size
        <input
          type="number"
          min={10}
          max={24}
          value={settings.font_size}
          onChange={(e) => onUpdate({ font_size: parseInt(e.target.value) || 14 })}
          style={inputStyle}
        />
      </label>

      <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', color: 'var(--text-dim)' }}>
        Cursor
        <select
          value={settings.cursor_style}
          onChange={(e) => onUpdate({ cursor_style: e.target.value as TerminalSettings['cursor_style'] })}
          style={selectStyle}
        >
          <option value="block">Block</option>
          <option value="bar">Bar</option>
          <option value="underline">Underline</option>
        </select>
      </label>

      <label style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', color: 'var(--text-dim)' }}>
        Scrollback
        <select
          value={settings.scrollback_lines}
          onChange={(e) => onUpdate({ scrollback_lines: parseInt(e.target.value) || 5000 })}
          style={selectStyle}
        >
          <option value={1000}>1K</option>
          <option value={5000}>5K</option>
          <option value={10000}>10K</option>
          <option value={50000}>50K</option>
        </select>
      </label>
    </div>
  );
}

/** Shell profile picker shown next to '+'. Lists discovered shells (PowerShell,
 *  pwsh, cmd, Git Bash, WSL distros - whatever the backend reports available);
 *  picking one opens a new tab with that shell. */
function ShellProfileDropdown({ onPick, onClose }: { onPick: (profile: ShellProfile) => void; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [profiles, setProfiles] = useState<ShellProfile[] | null>(null);

  useEffect(() => {
    const handler = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    document.addEventListener('mousedown', handler);
    return () => document.removeEventListener('mousedown', handler);
  }, [onClose]);

  useEffect(() => {
    let alive = true;
    fetchShellProfiles().then((list) => {
      if (!alive) return;
      setProfiles(list.filter((p) => p.available !== false));
    }).catch(() => alive && setProfiles([]));
    return () => { alive = false; };
  }, []);

  const wslProfiles = (profiles || []).filter((p) => p.name.startsWith('WSL'));
  const localProfiles = (profiles || []).filter((p) => !p.name.startsWith('WSL'));

  return (
    <div
      ref={ref}
      className="terminal-popover terminal-shell-popover"
      role="menu"
      aria-label="Open a terminal with a specific shell"
      onMouseDown={(e) => e.stopPropagation()}
    >
      {profiles === null && (
        <div className="terminal-menu-note">Loading shells…</div>
      )}
      {localProfiles.map((p) => (
        <button
          key={p.path + p.name}
          type="button"
          role="menuitem"
          onClick={() => { onPick(p); onClose(); }}
          className="terminal-menu-item"
          title={p.path}
        >
          <PhosphorIcon icon={TerminalIcon} size={13} strokeWidth={1.6} color="currentColor" />
          {prettyShellName(p.name)}
        </button>
      ))}
      {wslProfiles.length > 0 && (
        <>
          <div className="terminal-menu-sep" role="separator" />
          {wslProfiles.map((p) => (
            <button
              key={p.path + p.name}
              type="button"
              role="menuitem"
              onClick={() => { onPick(p); onClose(); }}
              className="terminal-menu-item"
              title={p.path}
            >
              <PhosphorIcon icon={TerminalIcon} size={13} strokeWidth={1.6} color="currentColor" />
              {prettyShellName(p.name)}
            </button>
          ))}
        </>
      )}
      {profiles !== null && profiles.length === 0 && (
        <div className="terminal-menu-note">No shells found</div>
      )}
    </div>
  );
}

function prettyShellName(name: string): string {
  if (name === 'Windows PowerShell') return 'PowerShell';
  return name;
}

const inputStyle: React.CSSProperties = {
  width: 64,
  background: 'var(--bg-hover)',
  border: '1px solid var(--border-subtle)',
  borderRadius: 4,
  color: 'var(--text-main)',
  padding: '2px 6px',
  fontSize: 'var(--font-xs)',
  outline: 'none',
  textAlign: 'center',
};

const selectStyle: React.CSSProperties = {
  ...inputStyle,
  width: 80,
};

export const TerminalPanel = memo(function TerminalPanel({ isActive: _isActive, tabId: _tabId }: { isActive?: boolean; tabId?: string } = {}) {
  const terminalTabs = useStore((s) => s.terminalTabs);
  const activeTerminalTabId = useStore((s) => s.activeTerminalTabId);
  const currentDir = useStore((s) => s.currentDir);
  const createTerminalTab = useStore((s) => s.createTerminalTab);
  const closeTerminalTab = useStore((s) => s.closeTerminalTab);
  const setActiveTerminalTab = useStore((s) => s.setActiveTerminalTab);
  const renameTerminalTab = useStore((s) => s.renameTerminalTab);
  const restoreTerminalTabs = useStore((s) => s.restoreTerminalTabs);
  const terminalSettings = useStore((s) => s.terminalSettings);
  const setTerminalSettings = useStore((s) => s.setTerminalSettings);
  const setTerminalVisible = useStore((s) => s.setTerminalVisible);
  const terminalFullscreen = useStore((s) => s.terminalFullscreen);
  const setTerminalFullscreen = useStore((s) => s.setTerminalFullscreen);

  // Split panes + shell-profile memory (terminal slice). The LAYOUT is the tree
  // in `features/terminal/splitLayout.ts`; the slice only owns the pane records
  // and the persisted pane COUNT.
  const lastShellsByProject = useStore((s) => s.lastShellsByProject);
  const setLastShellForProject = useStore((s) => s.setLastShellForProject);
  // Mirrored from the module-level split tree so the tab strip's split buttons
  // know the current pane count and whether the cap is reached.
  const [splitTree, setSplitTree] = useState<TerminalNode>(() => getTerminalSplitLayout());
  // Focus is a cursor, not a tree shape. The tree value is identical after a
  // focus move, so a nonce is what re-renders the toolbar's focused-pane actions.
  const [, setFocusTick] = useState(0);
  useEffect(() => subscribeTerminalSplitLayout(() => {
    setSplitTree(getTerminalSplitLayout());
    setFocusTick((n) => n + 1);
  }), []);
  // The global keymap's "list shells" action. It lives here because the shell
  // dropdown is local component state, not a store field.
  useEffect(() => {
    const open = () => setShellMenuOpen(true);
    window.addEventListener('haru:list-shells', open);
    return () => window.removeEventListener('haru:list-shells', open);
  }, []);
  const splitPaneCount = paneCount(splitTree);
  const splitAtCap = splitPaneCount >= MAX_TERMINAL_PANES;
  // The pane the next split acts on. Set by the pane shell on right-click or
  // focus, so the menu's "split right" is true of the pane you clicked.
  const [menuPaneId, setMenuPaneId] = useState<string>(PRIMARY_PANE_ID);

  const projectPath = useHaruStore((s) => s.currentProject?.path);

  // Memoised, not recomputed: this feeds the tab strip, the keyboard handler and
  // the active-tab repair below, and a fresh array on every render made each of
  // those effects that depend on it re-run on every render of the panel.
  const visibleTabs = useMemo(
    () => (projectPath ? terminalTabs.filter((t) => isPathWithin(t.cwd, projectPath)) : terminalTabs),
    [terminalTabs, projectPath],
  );

  const ptySessionMapRef = useRef<Map<string, string>>(new Map());
  const [contextMenu, setContextMenu] = useState<ContextMenuPosition | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [shellMenuOpen, setShellMenuOpen] = useState(false);
  // Tabs whose shell process exited without the user closing them.
  const [deadTabs, setDeadTabs] = useState<Set<string>>(new Set());
  // Tabs that have ever been selected. Only warm tabs own an xterm + PTY; a
  // restored-but-unopened tab stays cold, so relaunching cannot spawn ten
  // shells (or exhaust the backend's 12-PTY cap) before the user asks.
  const [warmTabs, setWarmTabs] = useState<Set<string>>(new Set());
  // Tabs whose PTY reported itself ready. Drives the honest tab dot.
  const [readyTabs, setReadyTabs] = useState<Set<string>>(new Set());
  // tabId -> why its PTY never came up. Cleared on success / on retry.
  const [ptyErrors, setPtyErrors] = useState<Record<string, string>>({});
  // Bumped per tab to force TerminalInstance to re-create a failed PTY.
  const [retryNonce, setRetryNonce] = useState<Record<string, number>>({});
  // tabId -> the last OSC 133 exit code, when shell integration reported one.
  const [lastExitById, setLastExitById] = useState<Record<string, number | null>>({});
  // Bumped whenever ANY pane's running command changes. The commands themselves
  // live in a module-level registry (the pane that owns them cannot render
  // this header), so this is the subscription that makes the header react.
  const [runningNonce, setRunningNonce] = useState(0);
  // Same idea for a debug session that got attached to one of this panel's tabs.
  const [debugLinkNonce, setDebugLinkNonce] = useState(0);

  useEffect(() => subscribeRunningCommands(() => setRunningNonce((n) => n + 1)), []);
  useEffect(() => subscribeDebugLinks(() => setDebugLinkNonce((n) => n + 1)), []);
  // `haru:run-in-pty`-style seams: the debug view (or anything else) asks for a
  // command to be run in a terminal, and reports a debug session. Neither has
  // to import anything from this file.
  useEffect(() => installRunHandoffListeners(), []);

  useEffect(() => {
    const onPaneMenu = (e: Event) => {
      const detail = (e as CustomEvent<TerminalPaneMenuDetail>).detail;
      if (!detail || !detail.paneId) return;
      setMenuPaneId(detail.paneId);
      setContextMenu({ x: detail.x, y: detail.y, text: detail.text });
    };
    window.addEventListener(PANE_MENU_EVENT, onPaneMenu);
    return () => window.removeEventListener(PANE_MENU_EVENT, onPaneMenu);
  }, []);

  // No effect needed for the restored-tab notice: `restoreTerminalTabs` marks
  // the tabs in a module-level set immediately BEFORE its store write, and this
  // component subscribes to `terminalTabs`, so the render that shows the tab is
  // the first render where `isRestored` can answer for it.

  const setPtyError = useCallback((tabId: string, message: string) => {
    setPtyErrors((prev) => {
      if (!message) {
        if (!(tabId in prev)) return prev;
        const next = { ...prev };
        delete next[tabId];
        return next;
      }
      if (prev[tabId] === message) return prev;
      return { ...prev, [tabId]: message };
    });
  }, []);

  /** Remove every per-tab state record when a tab is closed for good. */
  const forgetTab = useCallback((tabId: string) => {
    setWarmTabs((prev) => {
      if (!prev.has(tabId)) return prev;
      const next = new Set(prev);
      next.delete(tabId);
      return next;
    });
    setReadyTabs((prev) => {
      if (!prev.has(tabId)) return prev;
      const next = new Set(prev);
      next.delete(tabId);
      return next;
    });
    setDeadTabs((prev) => {
      if (!prev.has(tabId)) return prev;
      const next = new Set(prev);
      next.delete(tabId);
      return next;
    });
    setPtyErrors((prev) => {
      if (!(tabId in prev)) return prev;
      const next = { ...prev };
      delete next[tabId];
      return next;
    });
    setLastExitById((prev) => {
      if (!(tabId in prev)) return prev;
      const next = { ...prev };
      delete next[tabId];
      return next;
    });
    setRetryNonce((prev) => {
      if (!(tabId in prev)) return prev;
      const next = { ...prev };
      delete next[tabId];
      return next;
    });
  }, []);

  const retryPty = useCallback((tabId: string) => {
    setPtyErrors((prev) => {
      const next = { ...prev };
      delete next[tabId];
      return next;
    });
    setDeadTabs((prev) => {
      if (!prev.has(tabId)) return prev;
      const next = new Set(prev);
      next.delete(tabId);
      return next;
    });
    setReadyTabs((prev) => {
      if (!prev.has(tabId)) return prev;
      const next = new Set(prev);
      next.delete(tabId);
      return next;
    });
    setWarmTabs((prev) => (prev.has(tabId) ? prev : new Set(prev).add(tabId)));
    setRetryNonce((prev) => ({ ...prev, [tabId]: (prev[tabId] ?? 0) + 1 }));
  }, []);

  // Selecting a tab warms it for the rest of the session. Warm tabs keep their
  // xterm buffer and shell; cold tabs cost nothing.
  useEffect(() => {
    if (_isActive === false || !activeTerminalTabId) return;
    setWarmTabs((prev) => (
      prev.has(activeTerminalTabId) ? prev : new Set(prev).add(activeTerminalTabId)
    ));
  }, [_isActive, activeTerminalTabId]);

  /** What the tab dot is allowed to claim. */
  const stateForTab = useCallback((tabId: string): TerminalTabState => {
    if (ptyErrors[tabId]) return 'error';
    if (deadTabs.has(tabId)) return 'exited';
    if (readyTabs.has(tabId)) return 'ready';
    if (warmTabs.has(tabId) || (tabId === activeTerminalTabId && _isActive !== false)) return 'starting';
    return 'cold';
  }, [ptyErrors, deadTabs, readyTabs, warmTabs, activeTerminalTabId, _isActive]);

  // Arrow-key tab navigation keeps focus in the strip (that is what a keyboard
  // user expects from a tablist), so it suppresses the focus-to-terminal hop the
  // pointer path performs.
  const suppressTerminalFocusRef = useRef(false);
  const requestTerminalFocus = useCallback((tabId: string) => {
    window.setTimeout(() => {
      window.dispatchEvent(new CustomEvent('haru:focus-terminal', { detail: tabId }));
    }, 40);
  }, []);
  const activateTerminalTab = useCallback((tabId: string) => {
    setActiveTerminalTab(tabId);
    // When the id actually changes, the effect below already requests focus on
    // the next commit. Asking here too queued two focus events 40ms apart, and
    // the second one could land while the pane was mid-switch. Clicking the
    // tab that is already active changes no id, so that case is the one this
    // call is for.
    if (tabId === activeTerminalTabId) requestTerminalFocus(tabId);
  }, [setActiveTerminalTab, requestTerminalFocus, activeTerminalTabId]);
  const moveTabSelection = useCallback((fromId: string, delta: number) => {
    if (visibleTabs.length < 2) return;
    const index = visibleTabs.findIndex((t) => t.id === fromId);
    if (index < 0) return;
    const next = visibleTabs[(index + delta + visibleTabs.length) % visibleTabs.length];
    suppressTerminalFocusRef.current = true;
    setActiveTerminalTab(next.id);
    requestAnimationFrame(() => {
      document
        .querySelector<HTMLElement>(`.terminal-tab[data-tab-id="${CSS.escape(next.id)}"]`)
        ?.focus();
    });
  }, [visibleTabs, setActiveTerminalTab]);

  // A tab click changes what the user is LOOKING at; it must also change what
  // the keyboard talks to. Focus stays on <body> after a click on the tab
  // strip, so without this the next keystroke reached no shell at all.
  useEffect(() => {
    if (_isActive === false || !activeTerminalTabId) return;
    if (suppressTerminalFocusRef.current) {
      suppressTerminalFocusRef.current = false;
      return;
    }
    const timer = window.setTimeout(() => {
      window.dispatchEvent(new CustomEvent('haru:focus-terminal', { detail: activeTerminalTabId }));
    }, 40);
    return () => window.clearTimeout(timer);
  }, [_isActive, activeTerminalTabId]);

  const restoredRef = useRef<string>('');
  // Restore is async (database read), so the auto-create effect below must know
  // when it has SETTLED, not merely started. A ref alone was the bug: the effect
  // ran once while restore was in flight, bailed, and never re-ran when the
  // restore finished with zero tabs - so a project with no saved terminals got
  // an empty panel instead of a shell.
  // Starts true so the bootstrap effect cannot race the restore read in the
  // same commit: the effect below runs after this component commits, and the
  // restore's state update only lands on the next render, so auto-create would
  // otherwise spawn a shell before the saved tabs are known. The restore effect
  // clears it (or leaves it true until a project directory exists).
  const [restoring, setRestoring] = useState(true);
  useEffect(() => {
    if (currentDir && currentDir !== restoredRef.current) {
      restoredRef.current = currentDir;
      setRestoring(true);
      restoreTerminalTabs(currentDir).finally(() => setRestoring(false));
    }
  }, [currentDir, restoreTerminalTabs]);

  // Exactly-one bootstrap terminal, and it MUST be idempotent: React 19
  // StrictMode (main.tsx) runs this effect's setup twice in the same commit and
  // `currentDir` is rewritten by every live PTY's OSC 7 event, so a
  // no-guard version appended a fresh tab on each pass - the terminal fan-out.
  // A ref survives StrictMode's synthetic remount, so it dedupes both.
  const autoCreatedForRef = useRef('');
  useEffect(() => {
    if (visibleTabs.length > 0) {
      autoCreatedForRef.current = '';
      // A bootstrap failure is stale once any tab exists.
      setPtyError('__auto__', '');
      return;
    }
    if (!shouldBootstrapTerminal({
      visibleTabs: visibleTabs.length,
      currentDir,
      isActive: _isActive,
      restoring,
      autoCreatedFor: autoCreatedForRef.current,
    })) return;
    autoCreatedForRef.current = currentDir;
    createTerminalTab(currentDir).catch((e) => {
      autoCreatedForRef.current = '';
      const message = `Could not open a terminal in ${currentDir}: ${String(e)}`;
      setPtyError('__auto__', message);
      useStore.getState().addNotification(message, 'error');
    });
  }, [visibleTabs.length, currentDir, _isActive, restoring, createTerminalTab, setPtyError]);

  // Re-point the active tab when the one that was active is gone from the
  // visible set. `activeTerminalTabId` is a real dependency: it is the value
  // being tested, and adding it does not loop - the repair lands on a tab that
  // IS visible, so the next pass finds nothing to fix and stops.
  useEffect(() => {
    if (visibleTabs.length > 0 && !visibleTabs.some((t) => t.id === activeTerminalTabId)) {
      setActiveTerminalTab(visibleTabs[0].id);
    }
  }, [projectPath, terminalTabs, visibleTabs, activeTerminalTabId, setActiveTerminalTab]);

  const activePtyId = activeTerminalTabId && visibleTabs.some((t) => t.id === activeTerminalTabId)
    ? ptySessionMapRef.current.get(activeTerminalTabId) || null
    : null;

  useEffect(() => {
    if (activePtyId) {
      (window as ActiveSessionWindow).__haruActiveSession = activePtyId;
    } else {
      (window as ActiveSessionWindow).__haruActiveSession = null;
    }
  }, [activePtyId]);

  useEffect(() => {
    const handler = (e: Event) => {
      const ce = e as CustomEvent;
      const command = ce.detail?.command;
      if (!command || !activePtyId) return;
      terminalWrite(activePtyId, command + '\r').catch(() => {});
    };
    window.addEventListener('haru:run-in-pty', handler);
    return () => {
      window.removeEventListener('haru:run-in-pty', handler);
    };
  }, [activePtyId]);

  useEffect(() => {
    const handler = (e: Event) => {
      const ce = e as CustomEvent;
      const text = ce.detail?.text;
      if (!text || !activePtyId) return;
      terminalWrite(activePtyId, text).catch(() => {});
    };
    window.addEventListener('haru:paste-text', handler);
    return () => {
      window.removeEventListener('haru:paste-text', handler);
    };
  }, [activePtyId]);

  useEffect(() => {
    const handleNewTab = () => createTerminalTab(currentDir);
    const handleCloseTab = () => {
      if (activeTerminalTabId) closeTerminalTab(activeTerminalTabId);
    };
    const handleNextTab = () => {
      const idx = visibleTabs.findIndex(t => t.id === activeTerminalTabId);
      if (idx >= 0 && visibleTabs.length > 1) {
        const next = (idx + 1) % visibleTabs.length;
        setActiveTerminalTab(visibleTabs[next].id);
      }
    };
    const handlePrevTab = () => {
      const idx = visibleTabs.findIndex(t => t.id === activeTerminalTabId);
      if (idx >= 0 && visibleTabs.length > 1) {
        const prev = (idx - 1 + visibleTabs.length) % visibleTabs.length;
        setActiveTerminalTab(visibleTabs[prev].id);
      }
    };

    window.addEventListener('haru:new-tab', handleNewTab);
    window.addEventListener('haru:close-tab', handleCloseTab);
    window.addEventListener('haru:next-tab', handleNextTab);
    window.addEventListener('haru:prev-tab', handlePrevTab);
    return () => {
      window.removeEventListener('haru:new-tab', handleNewTab);
      window.removeEventListener('haru:close-tab', handleCloseTab);
      window.removeEventListener('haru:next-tab', handleNextTab);
      window.removeEventListener('haru:prev-tab', handlePrevTab);
    };
  }, [terminalTabs, visibleTabs, activeTerminalTabId, currentDir, createTerminalTab, closeTerminalTab, setActiveTerminalTab]);

  const handleNewTerminal = useCallback(() => {
    // Reuse the last shell profile chosen for this project, if any.
    const lastShell = projectPath ? lastShellsByProject[projectPath] : undefined;
    createTerminalTab(currentDir, undefined, lastShell);
  }, [createTerminalTab, currentDir, projectPath, lastShellsByProject]);

  const handlePickShell = useCallback((profile: ShellProfile) => {
    if (projectPath) setLastShellForProject(projectPath, profile.path);
    createTerminalTab(currentDir, undefined, profile.path);
  }, [createTerminalTab, currentDir, projectPath, setLastShellForProject]);

  /**
   * Split a pane along `direction`.
   *
   * The toolbar splits the pane that currently owns focus; the context menu
   * splits the pane it was opened over. Keeping those two entry points on one
   * function was a bug: `menuPaneId` only changes on right-click, so the
   * toolbar kept splitting the primary pane even after the user had focused a
   * secondary one.
   */
  const handleSplitForPane = useCallback(
    (direction: 'row' | 'col', paneId: string) => {
      const lastShell = projectPath ? lastShellsByProject[projectPath] : undefined;
      splitTerminalPane(paneId || getTerminalFocusPane(), direction, lastShell);
    },
    [projectPath, lastShellsByProject],
  );
  const handleSplit = useCallback(
    (direction: 'row' | 'col') => handleSplitForPane(direction, getTerminalFocusPane()),
    [handleSplitForPane],
  );
  const handleSplitRight = useCallback(() => handleSplit('row'), [handleSplit]);
  const handleSplitDown = useCallback(() => handleSplit('col'), [handleSplit]);

  /** Close the secondary pane the user is working in (never the primary one). */
  const closeFocusedPane = useCallback(() => {
    const pane = getTerminalFocusPane();
    if (!pane || pane === PRIMARY_PANE_ID) return;
    clearStoredTerminal(`split-${pane}`);
    closeTerminalSplitPaneById(pane);
  }, []);

  const handleCloseTerminal = useCallback(() => {
    if (activeTerminalTabId) {
      forgetTab(activeTerminalTabId);
      // Drop the persisted scrollback/pty id so a future tab never replays it.
      clearStoredTerminal(activeTerminalTabId);
      closeTerminalTab(activeTerminalTabId);
    }
  }, [activeTerminalTabId, closeTerminalTab, forgetTab]);

  /** Close every terminal except the active one. Each close kills the tab's
   *  whole process tree and releases its PTY lease (see `clearStoredTerminal`
   *  plus the store close), so no orphan shell survives in the background. */
  const handleCloseOtherTerminals = useCallback(async () => {
    if (!activeTerminalTabId) return;
    for (const tab of terminalTabs) {
      if (tab.id === activeTerminalTabId) continue;
      forgetTab(tab.id);
      clearStoredTerminal(tab.id);
    }
    await closeOtherTerminalTabs(activeTerminalTabId);
  }, [activeTerminalTabId, terminalTabs, forgetTab]);

  /** Close ALL terminals (and split panes) after confirming: every shell and
   *  the processes it spawned are stopped, not just discarded from the strip. */
  const handleCloseAllTerminals = useCallback(async () => {
    const count = useStore.getState().terminalTabs.length;
    if (count === 0) return;
    const confirmed = window.confirm(
      `Close all ${count} terminals? Their shells and running processes will be stopped.`,
    );
    if (!confirmed) return;
    // Suppress the auto-bootstrap for this directory: closing everything must
    // land on the empty state, not instantly reopen a fresh shell.
    autoCreatedForRef.current = currentDir;
    for (const tab of useStore.getState().terminalTabs) {
      forgetTab(tab.id);
      clearStoredTerminal(tab.id);
    }
    await closeAllTerminalTabs();
  }, [forgetTab, currentDir]);

  const handleClearTerminal = useCallback(() => {
    if (activeTerminalTabId) {
      window.dispatchEvent(new CustomEvent('haru:clear-terminal', { detail: activeTerminalTabId }));
    }
  }, [activeTerminalTabId]);

  /**
   * Stop a task from the palette. The task manager owns the list and its own
   * error rows, so this reports through a notification rather than pretending to
   * own the row - the two surfaces are deliberately not coupled.
   */
  const stopTaskByKey = useCallback(async (key: string) => {
    if (!key) return;
    try {
      await killTaskByKey(key, projectPath ?? null);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      useStore.getState().addNotification(`Could not stop that task — ${message}`, 'error');
    }
  }, [projectPath]);

  /**
   * Run a stored env profile in a fresh terminal. The profile's environment is
   * staged for the shell that is about to spawn (see `stageTerminalEnv`), not
   * prefixed onto the command, so the whole task - including anything it shells
   * out to - runs with the profile applied.
   */
  const runEnvProfileById = useCallback(async (profileId: string) => {
    if (!projectPath || !profileId) return;
    const profile = loadEnvProfiles(projectPath).find((p) => p.id === profileId);
    if (!profile) {
      useStore.getState().addNotification('That task profile no longer exists.', 'error');
      return;
    }
    const result = await runTaskInTerminal({
      command: profile.command,
      cwd: profileCwd(profile, projectPath),
      label: profile.name || profile.command,
      env: envProfileToArray(profile),
      origin: 'palette',
    });
    if (!result.dispatched) {
      useStore
        .getState()
        .addNotification(result.reason ?? 'The task could not be started', 'error');
    }
  }, [projectPath]);

  // The palette dispatches an opaque `run` payload; this is the only place that
  // knows what each one means. Every branch is an action the panel already had
  // (or a split action it already imported) - the palette adds a way in, never
  // a new behaviour.
  useEffect(() => {
    const onRun = (event: Event) => {
      const payload = (event as CustomEvent<{ run?: { kind?: string; [k: string]: unknown } }>).detail?.run;
      switch (payload?.kind) {
        case 'split':
          if (payload.direction === 'row' || payload.direction === 'col') handleSplit(payload.direction);
          break;
        case 'even-out-group':
          evenOutTerminalSplitGroup();
          break;
        case 'even-out-all':
          rebalanceTerminalSplitLayout();
          break;
        case 'close-pane': {
          const pane = getTerminalFocusPane();
          if (pane && pane !== PRIMARY_PANE_ID) {
            clearStoredTerminal(`split-${pane}`);
            closeTerminalSplitPaneById(pane);
          }
          break;
        }
        case 'close-all':
          collapseAllTerminalSplitPanes();
          break;
        case 'focus-next-pane':
          focusNextTerminalSplitPane();
          break;
        case 'new-tab':
          handleNewTerminal();
          break;
        case 'clear':
          handleClearTerminal();
          break;
        case 'next-tab':
          window.dispatchEvent(new CustomEvent('haru:next-tab'));
          break;
        case 'prev-tab':
          window.dispatchEvent(new CustomEvent('haru:prev-tab'));
          break;
        case 'search':
          useStore.getState().setTerminalSearch({ visible: true });
          break;
        case 'kill-task':
          void stopTaskByKey(String(payload.taskKey ?? ''));
          break;
        case 'run-profile':
          void runEnvProfileById(String(payload.profileId ?? ''));
          break;
        default:
          break;
      }
    };
    window.addEventListener(PALETTE_RUN_EVENT, onRun);
    return () => window.removeEventListener(PALETTE_RUN_EVENT, onRun);
  }, [handleSplit, handleNewTerminal, handleClearTerminal, stopTaskByKey, runEnvProfileById]);

  const activeTab = visibleTabs.find((t) => t.id === activeTerminalTabId);
  const activeCwd = compactCwd(activeTab?.cwd);
  const activeShell = shellDisplayName(activeTab?.shell);
  const activeWasRestored = Boolean(activeTab && isRestored(activeTab.id));
  const activeRestoredSummary =
    activeTab && activeWasRestored
      ? restorationSummary({
          processLost: true,
          cwdRestored: true,
          spawnCwd: activeTab.cwd,
          scrollback: hasStoredScrollback(activeTab.id) ? 'restored' : 'none',
        })
      : null;
  // `null` means "not reported yet" and must not render as "exit 0".
  const lastExit = activeTab ? lastExitById[activeTab.id] : undefined;
  const lastExitLabel = lastExit === undefined ? null : exitCodeLabel(lastExit);
  const lastExitTone = lastExit === 0 ? 'var(--success)' : 'var(--error)';
  // OSC 133: the command this pane is executing right now. Muted, and gone the
  // moment the command reports an exit code - an idle shell must not keep
  // claiming to be busy.
  const activeRunningCommand = activeTab ? runningCommandFor(activeTab.id) : null;
  const activeDebugLink = activeTab && debugLinkNonce >= 0 ? debugLinkForTab(activeTab.id) : null;
  // Read through the nonce so the header re-renders when either changes.
  void runningNonce;
  const focusedPane = getTerminalFocusPane();
  const canClosePane = splitPaneCount > 1 && focusedPane !== PRIMARY_PANE_ID;
  // The first shell is created by an effect, one tick after restore settles.
  // Showing "No terminal open" during that gap reads as a failure, so the
  // panel says it is opening one instead.
  const awaitingFirstTerminal =
    visibleTabs.length === 0 &&
    _isActive !== false &&
    Boolean(currentDir) &&
    !ptyErrors.__auto__ &&
    (restoring || autoCreatedForRef.current !== currentDir);

  return (
    <div className="terminal-panel">
      {visibleTabs.length > 0 && (
        <div
          className="terminal-bar"
          role="toolbar"
          aria-label="Terminal"
          // The bar lives inside the primary PaneShell, whose mousedown handler
          // focuses that pane. Without stopping it here, every toolbar click
          // reset focus to the primary pane - so "split" split the wrong pane.
          onMouseDown={(e) => e.stopPropagation()}
          onContextMenu={(e) => e.stopPropagation()}
        >
          <div className="terminal-tabstrip" role="tablist" aria-label="Terminal tabs">
            {visibleTabs.map((tab) => (
              <TerminalTabButton
                key={tab.id}
                tab={tab}
                isActive={tab.id === activeTerminalTabId}
                state={stateForTab(tab.id)}
                error={ptyErrors[tab.id]}
                onActivate={() => activateTerminalTab(tab.id)}
                onMove={(delta) => moveTabSelection(tab.id, delta)}
                onClose={() => {
                  forgetTab(tab.id);
                  clearStoredTerminal(tab.id);
                  closeTerminalTab(tab.id);
                }}
                onRename={(title) => renameTerminalTab(tab.id, title)}
              />
            ))}
          </div>
          {activeTab && (activeCwd || activeRestoredSummary || lastExitLabel) && (
            <div
              className="terminal-bar-context"
              title={activeRestoredSummary ?? `${activeTab.cwd}${activeTab.shell ? ` · ${activeTab.shell}` : ''}`}
            >
              {activeRestoredSummary ? (
                <span className="terminal-context-warn">{activeRestoredSummary}</span>
              ) : (
                <>
                  {activeCwd ? <span className="terminal-context-cwd">{activeCwd}</span> : null}
                  {activeShell ? <span className="terminal-context-shell">{activeShell}</span> : null}
                </>
              )}
              {lastExitLabel ? (
                <span
                  className="terminal-context-exit"
                  style={{ color: lastExitTone }}
                  title={`Last command exited with code ${lastExit}`}
                >
                  {lastExitLabel}
                </span>
              ) : null}
            </div>
          )}
          {/* A debug session attached to THIS terminal. It says which session and
              what state, not "debugging" - the state belongs to the debug side
              and the terminal is only where the user can see it. */}
          {activeDebugLink ? (
            <div
              className="terminal-bar-context terminal-bar-live"
              title={`${activeDebugLink.name} — ${activeDebugLink.status} — ${activeDebugLink.program}`}
            >
              <PhosphorIcon icon={Bug01Icon} size={11} strokeWidth={1.7} color="currentColor" />
              <span>{activeDebugLink.name} · {activeDebugLink.status}</span>
            </div>
          ) : null}
          {/* OSC 133: the command this pane is running, muted. Cleared the moment
              the command finishes, so a prompt waiting for input shows nothing. */}
          {activeRunningCommand ? (
            <div
              className="terminal-bar-context terminal-bar-live terminal-meta-live"
              title={`Running: ${activeRunningCommand}`}
            >
              <span>{activeRunningCommand}</span>
            </div>
          ) : null}
          <div className="terminal-actions">
            <button
              type="button"
              className="terminal-icon-btn terminal-bar-optional"
              onClick={() => useStore.getState().setTerminalSearch({ visible: true })}
              title="Find in terminal (Ctrl+F)"
              aria-label="Find in terminal"
            >
              <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className="terminal-icon-btn"
              onClick={handleSplitRight}
              disabled={splitAtCap}
              data-on={splitPaneCount > 1 || undefined}
              title={splitAtCap
                ? `Split limit reached — ${MAX_TERMINAL_PANES} panes is the maximum`
                : `Split this pane to the right (${splitPaneCount} of ${MAX_TERMINAL_PANES} panes)`}
              aria-label="Split this pane to the right"
            >
              <PhosphorIcon icon={LayoutTwoColumnIcon} size={15} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className="terminal-icon-btn"
              onClick={handleSplitDown}
              disabled={splitAtCap}
              data-on={splitPaneCount > 1 || undefined}
              title={splitAtCap
                ? `Split limit reached — ${MAX_TERMINAL_PANES} panes is the maximum`
                : `Split this pane below (${splitPaneCount} of ${MAX_TERMINAL_PANES} panes)`}
              aria-label="Split this pane below"
            >
              <PhosphorIcon icon={LayoutTwoRowIcon} size={15} strokeWidth={1.6} />
            </button>
            <button
              type="button"
              className="terminal-icon-btn terminal-bar-optional"
              onClick={() => {
                if (!terminalFullscreen) setTerminalVisible(true);
                setTerminalFullscreen(!terminalFullscreen);
              }}
              data-on={terminalFullscreen || undefined}
              title={terminalFullscreen ? 'Restore terminal' : 'Maximize terminal'}
              aria-label={terminalFullscreen ? 'Restore terminal' : 'Maximize terminal'}
              aria-pressed={terminalFullscreen}
            >
              <PhosphorIcon icon={terminalFullscreen ? Minimize02Icon : Maximize02Icon} size={14} strokeWidth={1.6} />
            </button>
            <TerminalActionsMenu
              hasSplits={splitPaneCount > 1}
              hasOtherTerminals={visibleTabs.length > 1}
              canClosePane={canClosePane}
              isFullscreen={terminalFullscreen}
              onNewTerminal={handleNewTerminal}
              onOpenShellMenu={() => setShellMenuOpen(true)}
              onSearch={() => useStore.getState().setTerminalSearch({ visible: true })}
              onClear={handleClearTerminal}
              onEvenOut={() => evenOutTerminalSplitGroup()}
              onToggleFullscreen={() => {
                if (!terminalFullscreen) setTerminalVisible(true);
                setTerminalFullscreen(!terminalFullscreen);
              }}
              onSettings={() => setSettingsOpen(true)}
              onCloseTerminal={handleCloseTerminal}
              onCloseOtherTerminals={() => void handleCloseOtherTerminals()}
              onCloseAllTerminals={() => void handleCloseAllTerminals()}
              onClosePane={closeFocusedPane}
              onCloseAllSplits={collapseAllTerminalSplitPanes}
            />
            <div className="terminal-new-group">
              <button
                type="button"
                className="terminal-icon-btn terminal-new-btn"
                onClick={handleNewTerminal}
                title="New Terminal (Ctrl+Shift+T)"
                aria-label="New Terminal"
              >
                <PhosphorIcon icon={Add01Icon} size={15} strokeWidth={1.7} />
              </button>
              <button
                type="button"
                className="terminal-icon-btn terminal-new-caret"
                onClick={() => setShellMenuOpen((v) => !v)}
                title="Open with a specific shell"
                aria-label="Open with a specific shell"
                aria-haspopup="menu"
                aria-expanded={shellMenuOpen}
                data-on={shellMenuOpen || undefined}
              >
                <PhosphorIcon icon={ChevronDownIcon} size={11} strokeWidth={1.8} />
              </button>
            </div>
          </div>
        </div>
      )}

      {settingsOpen && (
        <SettingsDropdown
          settings={terminalSettings}
          onUpdate={setTerminalSettings}
          onClose={() => setSettingsOpen(false)}
        />
      )}
      {shellMenuOpen && (
        <ShellProfileDropdown
          onPick={handlePickShell}
          onClose={() => setShellMenuOpen(false)}
        />
      )}

      <div className="terminal-body">
        {terminalTabs.map((tab) => {
          const isActiveTab = tab.id === activeTerminalTabId && visibleTabs.some((t) => t.id === tab.id);
          const panelVisible = _isActive !== false;
          const visibleNow = isActiveTab && panelVisible;
          // A cold tab owns no DOM and no PTY. Warm tabs keep both. Active tabs
          // are always mounted (unless the whole panel is hidden), so selecting
          // a restored tab starts exactly one shell.
          const shouldMount = warmTabs.has(tab.id) || visibleNow;
          return (
            <div
              key={tab.id}
              style={{
                position: 'absolute',
                inset: 0,
                display: visibleNow ? 'block' : 'none',
              }}
            >
              {shouldMount && (
                <TerminalInstance
                  tabId={tab.id}
                  active={visibleNow}
                  cwd={tab.cwd}
                  shell={tab.shell}
                  projectPath={projectPath}
                  retryNonce={retryNonce[tab.id] ?? 0}
                  onError={(message) => {
                    if (message) {
                      setReadyTabs((prev) => {
                        if (!prev.has(tab.id)) return prev;
                        const next = new Set(prev);
                        next.delete(tab.id);
                        return next;
                      });
                    }
                    setPtyError(tab.id, message);
                  }}
                  onCwdChange={(cwd) => persistTerminalTabCwd(tab.id, cwd)}
                  onGeometryChange={(rows, cols) => persistTerminalTabGeometry(tab.id, rows, cols)}
                  onCommandExit={(code) => {
                    setLastExitById((prev) => (prev[tab.id] === code ? prev : { ...prev, [tab.id]: code }));
                  }}
                  onSessionReady={(ptyId) => {
                    ptySessionMapRef.current.set(tab.id, ptyId);
                    // Published so the task manager can offer "focus this terminal":
                    // it is handed PTY ids, the tab strip is keyed by tab id.
                    registerTerminalPty(tab.id, ptyId);
                    setReadyTabs((prev) => (prev.has(tab.id) ? prev : new Set(prev).add(tab.id)));
                    setDeadTabs((prev) => {
                      if (!prev.has(tab.id)) return prev;
                      const next = new Set(prev);
                      next.delete(tab.id);
                      return next;
                    });
                    setPtyError(tab.id, '');
                    if (tab.id === activeTerminalTabId) {
                      (window as ActiveSessionWindow).__haruActiveSession = ptyId;
                    }
                  }}
                  onSessionClosed={() => {
                    unregisterTerminalPty(ptySessionMapRef.current.get(tab.id));
                    ptySessionMapRef.current.delete(tab.id);
                  }}
                  onProcessExited={() => {
                    setReadyTabs((prev) => {
                      if (!prev.has(tab.id)) return prev;
                      const next = new Set(prev);
                      next.delete(tab.id);
                      return next;
                    });
                    setDeadTabs((prev) => {
                      if (prev.has(tab.id)) return prev;
                      const next = new Set(prev);
                      next.add(tab.id);
                      return next;
                    });
                  }}
                />
              )}
              {deadTabs.has(tab.id) && !ptyErrors[tab.id] && (
                <div className="terminal-exit" role="status">
                  <PhosphorIcon icon={AlertCircleIcon} size={14} strokeWidth={1.7} color="var(--error)" />
                  <span className="terminal-exit-copy">
                    <span className="terminal-exit-title">Shell exited</span>
                    {typeof lastExitById[tab.id] === 'number' ? (
                      <span className="terminal-exit-code">
                        {exitCodeLabel(lastExitById[tab.id])}
                      </span>
                    ) : null}
                    <span className="terminal-exit-note">Scrollback is intact.</span>
                  </span>
                  <button
                    type="button"
                    onClick={() => retryPty(tab.id)}
                    className="terminal-text-btn"
                    title="Start a fresh shell in this tab"
                  >
                    Restart
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      forgetTab(tab.id);
                      clearStoredTerminal(tab.id);
                      closeTerminalTab(tab.id);
                    }}
                    className="terminal-icon-btn"
                    title="Close this terminal"
                    aria-label={`Close ${tab.title}`}
                  >
                    <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.8} />
                  </button>
                </div>
              )}
              {ptyErrors[tab.id] && (
                <div className="terminal-error" role="alert">
                  <div className="terminal-error-head">
                    <PhosphorIcon icon={AlertCircleIcon} size={16} strokeWidth={1.7} color="var(--error)" />
                    <span>Shell failed to start</span>
                  </div>
                  <pre className="terminal-error-detail">{ptyErrors[tab.id]}</pre>
                  <div className="terminal-error-actions">
                    <button
                      type="button"
                      onClick={() => retryPty(tab.id)}
                      className="terminal-primary-btn"
                      title="Retry spawning a shell for this tab"
                    >
                      Retry
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        forgetTab(tab.id);
                        clearStoredTerminal(tab.id);
                        closeTerminalTab(tab.id);
                      }}
                      className="terminal-secondary-btn"
                      title="Close this terminal"
                    >
                      Close terminal
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}

        {visibleTabs.length === 0 && awaitingFirstTerminal && (
          <div className="terminal-empty" aria-live="polite">
            <div className="terminal-empty-icon">
              <Loader variant="dots" size={3} gap={3} style={{ color: 'var(--text-dim)' }} />
            </div>
            <div className="terminal-empty-title">Opening terminal…</div>
            <p className="terminal-empty-copy">Restoring this project&apos;s shells.</p>
          </div>
        )}

        {visibleTabs.length === 0 && !awaitingFirstTerminal && (
          <div className="terminal-empty" role="status">
            <div className="terminal-empty-icon">
              <PhosphorIcon icon={TerminalIcon} size={22} strokeWidth={1.5} color="currentColor" />
            </div>
            <div className="terminal-empty-title">
              {ptyErrors.__auto__ ? 'Terminal could not start' : 'No terminal open'}
            </div>
            {ptyErrors.__auto__ ? (
              <p className="terminal-empty-copy terminal-empty-error">{ptyErrors.__auto__}</p>
            ) : (
              <p className="terminal-empty-copy">
                A shell opens in{' '}
                <code className="terminal-empty-path">{compactCwd(projectPath || currentDir, 2) || 'this project'}</code>.
              </p>
            )}
            <div className="terminal-empty-actions">
              <button type="button" className="terminal-primary-btn" onClick={handleNewTerminal}>
                {ptyErrors.__auto__ ? 'Try again' : 'New terminal'}
              </button>
              <button type="button" className="terminal-secondary-btn" onClick={() => setShellMenuOpen(true)}>
                Choose shell…
              </button>
            </div>
            <span className="terminal-empty-hint">Ctrl+Shift+T</span>
          </div>
        )}
      </div>

      {contextMenu && (
        <ContextMenu
          position={contextMenu}
          onClose={() => setContextMenu(null)}
          onNewTerminal={handleNewTerminal}
          onCloseTerminal={handleCloseTerminal}
          onClearTerminal={handleClearTerminal}
          splitRight={() => handleSplitForPane('row', menuPaneId || PRIMARY_PANE_ID)}
          splitDown={() => handleSplitForPane('col', menuPaneId || PRIMARY_PANE_ID)}
          // The menu is opened over a specific pane, so "Even out the panes"
          // acts on the group that pane belongs to - not the whole tree.
          rebalanceSplits={() => evenOutTerminalSplitGroup(menuPaneId || getTerminalFocusPane())}
          hasSplit={splitPaneCount > 1}
          splitLimitReached={splitAtCap}
          onCloseSplit={collapseAllTerminalSplitPanes}
        />
      )}
    </div>
  );
});
