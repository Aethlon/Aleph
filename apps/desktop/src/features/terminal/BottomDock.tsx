// BottomDock - VS Code-style bottom panel dock: Terminal / Problems / Output /
// Ports / Debug Console as sibling tabs sharing the single `terminal-panel`
// ResizablePanel slot in AppShell (see docs/UI_STYLE_GUIDE.md Â§3 layout
// contract). Terminal keeps its own internal tab strip (multiple PTY
// sessions) - this outer strip only switches which panel is visible, mirroring
// how Zed's `Dock` (multiple panels) is a distinct concern from a panel's own
// `PanelTabs` (e.g. Zed's terminal panel manages its own instance tabs too).
//
// Each tab is mounted (not unmounted) once visited so its state (scroll
// position, xterm buffers, in-flight polls) survives switching tabs - this
// matches how SlidePanelViewer keeps inactive editor tabs alive via
// `display: none` rather than remounting.
import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  TerminalIcon,
  MagnifyingGlassIcon as Search01Icon,
  ActivityIcon as Activity01Icon,
  WarningCircleIcon as AlertCircleIcon,
  TerminalWindowIcon as ConsoleIcon,
  PlugIcon as Plug01Icon,
} from '@phosphor-icons/react';
import { listen } from '@tauri-apps/api/event';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import type { BottomDockTabId } from '../../store/types';
import { TerminalSplitView } from './TerminalSplitView';
import { TaskManagerPanel } from './TaskManagerPanel';
import { TerminalCommandPalette, PALETTE_OPEN_EVENT } from './TerminalCommandPalette';
import { listTasks, projectTasks, type ProjectedTask } from './taskManager';
import { terminalPtyForTab } from './sessionPersistence';
import { paneCount } from './splitLayout';
import { getTerminalFocusPane, getTerminalSplitLayout, subscribeTerminalSplitLayout } from '../../store/terminalStore';
import { loadEnvProfiles, seedEnvProfilesIfAbsent, type TaskEnvProfile } from './envProfiles';
import SearchPanel from '../search/SearchPanel';
import DiagnosticsPanel from '../../components/DiagnosticsPanel';
import OutputPanel from '../../components/OutputPanel';
import PortsPanel from '../../components/PortsPanel';
import DebugConsole from '../../components/debug/DebugConsole';
import { getDiagnosticSummary } from '../../lib/api/diagnostics';
import { fsExists } from '../../lib/api/files';
import { useSurfaceSwitch } from '../../lib/surfaceContext';
import './bottom-dock.css';

interface DockTabDescriptor {
  id: BottomDockTabId;
  label: string;
  icon: typeof TerminalIcon;
}

// Explicit, ordered list - mirrors Zed's `activation_priority` discipline
// (dock.rs) so tab order is a deliberate decision, not registration order.
//
// Debug Console is deliberately NOT listed while the debugger surface is
// unfinished. Its panel stays mounted below (and `BottomDockTabId` still has
// the id), so persisted state and the code path remain valid; the effect in
// `BottomDock` redirects a stale `debug` selection to Terminal instead of
// landing on a hidden body.
const DOCK_TABS: DockTabDescriptor[] = [
  { id: 'terminal', label: 'Terminal', icon: TerminalIcon },
  { id: 'tasks', label: 'Tasks', icon: Activity01Icon },
  { id: 'search', label: 'Search', icon: Search01Icon },
  { id: 'problems', label: 'Problems', icon: AlertCircleIcon },
  { id: 'output', label: 'Output', icon: ConsoleIcon },
  { id: 'ports', label: 'Ports', icon: Plug01Icon },
];

function DockTabButton({
  tab,
  isActive,
  badge,
  onActivate,
}: {
  tab: DockTabDescriptor;
  isActive: boolean;
  badge?: { count: number; tone: 'error' | 'warning' };
  onActivate: () => void;
}) {
  return (
    <button
      onClick={onActivate}
      className={`bottom-dock-tab ${isActive ? 'active' : ''}`}
      title={tab.label}
      role="tab"
      aria-selected={isActive}
    >
      <PhosphorIcon icon={tab.icon} size={13} strokeWidth={1.5} />
      <span>{tab.label}</span>
      {badge && badge.count > 0 && (
        <span className={`bottom-dock-badge ${badge.tone}`}>{badge.count}</span>
      )}
    </button>
  );
}

export const BottomDock = memo(function BottomDock({ isActive }: { isActive?: boolean }) {
  const surfaceSwitch = useSurfaceSwitch();
  // The IDE stays mounted behind the ADE. Suspending the terminal's active
  // state while hidden stops its focus/refit work without touching the PTY,
  // which keeps running in the backend.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'ide';
  const activeTab = useStore((s) => s.bottomDockTab);
  const setActiveTab = useStore((s) => s.setBottomDockTab);
  // The Debug Console tab is not visible right now (see DOCK_TABS). A dock
  // restored on `bottomDockTab: 'debug'` would otherwise show no tab selected
  // and a body belonging to a panel the user cannot reach; land on Terminal
  // immediately (effectiveTab), and write the correction back so the persisted
  // value does not keep resurrecting the hidden panel.
  const effectiveTab: BottomDockTabId = activeTab === 'debug' ? 'terminal' : activeTab;
  useEffect(() => {
    if (activeTab === 'debug') setActiveTab('terminal');
  }, [activeTab, setActiveTab]);
  const terminalTabs = useStore((s) => s.terminalTabs);
  const [problemCount, setProblemCount] = useState(0);
  const [problemTone, setProblemTone] = useState<'error' | 'warning'>('error');

  // -- command palette -------------------------------------------------------
  // It opens from the dock tab strip (a panel control, so it belongs here and
  // not in the titlebar) and from anywhere that dispatches
  // `haru:terminal-palette-open` - a keybinding, a future editor command, the
  // task manager. The rows are rebuilt from live state every time it opens, so
  // it never offers "Close this pane" for a dock that is not split.
  const [paletteOpen, setPaletteOpen] = useState(false);
  useEffect(() => {
    const open = () => setPaletteOpen(true);
    window.addEventListener(PALETTE_OPEN_EVENT, open);
    return () => window.removeEventListener(PALETTE_OPEN_EVENT, open);
  }, []);

  // Pane count, read through the tree so the palette agrees with the layout the
  // user is actually looking at.
  const [, setSplitNonce] = useState(0);
  useEffect(() => subscribeTerminalSplitLayout(() => setSplitNonce((n) => n + 1)), []);

  // Running tasks, for the palette's "Stop â€¦" rows. Polled on the same cadence
  // the task manager uses while something is in flight and slower when idle, so
  // opening the palette never introduces a second timer that races it.
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const [taskRows, setTaskRows] = useState<ProjectedTask[]>([]);
  const refreshTasks = useCallback(async () => {
    try {
      const raw = await listTasks(projectPath ?? null);
      const terminalsByPty = new Map<string, { tabId: string; title?: string }>();
      for (const tab of terminalTabs) {
        const pty = terminalPtyForTab(tab.id);
        if (pty) terminalsByPty.set(pty, { tabId: tab.id, title: tab.title });
      }
      setTaskRows(projectTasks(raw, { terminalsByPty }));
    } catch {
      // A failed read must not empty the palette of the actions that do not
      // need the backend at all (split, clear, close). Leave the last list.
    }
  }, [projectPath, terminalTabs]);
  useEffect(() => {
    // Polls only while the palette is open *and* the IDE surface is showing:
    // the palette's open state survives being hidden behind the ADE, and a
    // timer for an invisible list is exactly the hidden-surface work the
    // surface guard exists to stop.
    if (!paletteOpen || !surfaceActive) return;
    void refreshTasks();
    const running = taskRows.some((t) => t.status === 'running');
    const timer = setInterval(() => void refreshTasks(), running ? 2000 : 15_000);
    return () => clearInterval(timer);
    // `taskRows` only sets the cadence; re-running on it would restart the
    // interval on every poll.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [paletteOpen, refreshTasks, surfaceActive]);

  // Per-project env profiles for the palette's "Run a task" rows. Seeding is a
  // filesystem probe (`fs_exists` per marker file), so it is armed when the
  // palette opens - the same trigger the task list uses - and lands a tick
  // later. The rows used to never land at all: the probe was a literal
  // `hasFile: () => false`, which makes every seed skip itself.
  const [seededProfiles, setSeededProfiles] = useState<TaskEnvProfile[]>([]);
  useEffect(() => {
    if (!paletteOpen || !projectPath) return;
    let live = true;
    void seedEnvProfilesIfAbsent(projectPath, fsExists).then((profiles) => {
      if (live) setSeededProfiles(profiles);
    });
    return () => {
      live = false;
    };
  }, [paletteOpen, projectPath]);

  const paletteContext = useMemo(() => {
    // Read through storage rather than the probe result, so what the palette
    // shows is what the run path will look up. `seededProfiles` is only the
    // signal that seeding has settled for this project.
    const profiles = projectPath ? loadEnvProfiles(projectPath) : seededProfiles;
    return {
      paneCount: paneCount(getTerminalSplitLayout()),
      focusPane: getTerminalFocusPane(),
      runningTasks: taskRows
        .filter((t) => t.status === 'running')
        .map((t) => ({ key: t.key, label: t.label, killable: t.killable })),
      profiles: profiles.map((p) => ({ id: p.id, name: p.name, command: p.command })),
    };
  }, [projectPath, seededProfiles, taskRows]);

  // Badge on the Problems tab mirrors the status bar chip - same
  // event-driven refresh, independent instance since this lives in a
  // different part of the tree.
  useEffect(() => {
    let debounceTimer: ReturnType<typeof setTimeout> | null = null;
    const fetchSummary = () => {
      void getDiagnosticSummary().then((s) => {
        if (s.error_count > 0) { setProblemCount(s.error_count); setProblemTone('error'); }
        else if (s.warning_count > 0) { setProblemCount(s.warning_count); setProblemTone('warning'); }
        else setProblemCount(0);
      }).catch(() => {});
    };
    fetchSummary();
    let unlisten: (() => void) | undefined;
    listen('diagnostics-updated', () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      debounceTimer = setTimeout(fetchSummary, 80);
    }).then((fn) => { unlisten = fn; }).catch(() => {});
    return () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      unlisten?.();
    };
  }, []);

  return (
    <div className="bottom-dock">
      <div className="bottom-dock-tabstrip" role="tablist" aria-label="Bottom panels">
        {DOCK_TABS.map((tab) => (
          <DockTabButton
            key={tab.id}
            tab={tab}
            isActive={effectiveTab === tab.id}
            badge={tab.id === 'problems' ? { count: problemCount, tone: problemTone } : undefined}
            onActivate={() => setActiveTab(tab.id)}
          />
        ))}
        <div className="bottom-dock-tabstrip-spacer" />
        <button
          type="button"
          className="bottom-dock-palette-btn"
          title="Find or run a terminal command"
          aria-label="Find or run a terminal command"
          onClick={() => setPaletteOpen(true)}
        >
          <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.6} color="currentColor" />
          <span>Commands</span>
        </button>
      </div>
      <div className="bottom-dock-body">
        {/* Terminal stays mounted whenever the dock itself is visible, since
            xterm instances are expensive to tear down/recreate and PTY output
            streams continuously regardless of which tab is focused. */}
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'terminal' ? 'block' : 'none' }}>
          <TerminalSplitView isActive={isActive && surfaceActive && effectiveTab === 'terminal'} />
        </div>
        {/* The task manager polls, so it stays mounted like the terminal does:
            tearing it down on every tab switch would reset the list and drop an
            in-flight Stop. */}
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'tasks' ? 'block' : 'none' }}>
          <TaskManagerPanel />
        </div>
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'search' ? 'block' : 'none' }}>
          <SearchPanel />
        </div>
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'problems' ? 'block' : 'none' }}>
          <DiagnosticsPanel />
        </div>
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'output' ? 'block' : 'none' }}>
          <OutputPanel />
        </div>
        <div style={{ position: 'absolute', inset: 0, display: effectiveTab === 'ports' ? 'block' : 'none' }}>
          <PortsPanel />
        </div>
        {/* Debug Console is retained and mounted, but not reachable from the
            strip until the debugger surface ships. */}
        <div style={{ position: 'absolute', inset: 0, display: 'none' }}>
          <DebugConsole />
        </div>
      </div>
      {/* Inside the dock, not the window: the palette is a panel surface, so it
          is clipped by the dock's box like every other dock panel. */}
      <TerminalCommandPalette
        open={paletteOpen}
        context={paletteContext}
        onClose={() => setPaletteOpen(false)}
      />
    </div>
  );
});
