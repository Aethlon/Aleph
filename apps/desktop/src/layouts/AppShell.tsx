import {
  useState,
  useEffect,
  useRef,
  useCallback,
  useMemo,
  memo,
  Component,
  ReactNode,
  lazy,
  Suspense,
  type CSSProperties,
} from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { usePanelRef, useDefaultLayout } from 'react-resizable-panels';
import { useStore } from '../store';
import { useHaruStore } from '../store/haruStore';
import { useAgentRunStore } from '../store/agentRunStore';
import { useWorldStore } from '../store/worldStore';
import { useVantaStore } from '../store/vantaStore';
import { useBookmarkStore } from '../store/bookmarkStore';
import { type FileNode } from '../store/types';
import { LeftSidebar, ChatPanel, TitleBar, type SidebarItem } from './workspace';
import {
  TOOL_PANEL_RAIL_WIDTH,
  TOOL_PANEL_DEFAULT_WIDTH,
  toolPanelBounds,
  useToolPanel,
} from './toolPanel';
import {
  PanelActions,
  SidebarFrame,
  SplitPane,
  SplitPaneHandle,
  SplitPanePanel,
  WorkbenchShell,
  createLayoutStorage,
  shouldPersistLayout,
  IDE_CENTER_REGION_SPEC,
  IDE_LAYOUT,
  IDE_MAIN_REGION_SPEC,
} from '../packages/workbench';
import { Loader } from '../packages/motion';
import BottomStatus from '../components/agentic/BottomStatus';
import UpdateBanner from '../components/UpdateBanner';
import SettingsOverlay from '../components/SettingsOverlay';
import ThemeSyncMount from '../components/ThemeSyncMount';
import ProjectSelector from '../components/ProjectSelector';
import { FONTS } from '../components/agentic/constants';
import { useWindowChrome } from '../lib/windowChrome';
import { open } from '@tauri-apps/plugin-dialog';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { invoke } from '@tauri-apps/api/core';
import { harnessApprovePlan, harnessRecoverTurns } from '../lib/api/harness';
import { providerGetKey, providerList } from '../lib/api/providers';
import { globalEventBus } from '../lib/agent/stream/event-bus';
import { PhosphorIcon } from '../components/PhosphorIcon';
import {
  FolderIcon as Folder01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  WarningCircleIcon as AlertCircleIcon,
  FilePlusIcon as FileAddIcon,
  FolderPlusIcon as FolderAddIcon,
  ArrowClockwiseIcon as RefreshIcon,
  ShieldIcon as Shield01Icon,
} from '@phosphor-icons/react';
import { ArtifactOverlayPortal } from '../components/ArtifactPreviewOverlay';
const DatabasePanel = lazy(() => import('../features/database/DatabasePanel'));
const DockerPanel = lazy(() => import('../features/docker/DockerPanel'));
import { applyLspAutoInstallPolicy, useLspStore } from '../lib/lsp/lspStore';
import { worktreeProjectMetadata } from '../lib/lsp/autoInstallPolicy';
import { MemoryPanel } from '../features/memory';
import HistoryPanel from '../components/HistoryPanel';
import FileTree from '../components/panels/FileTree';
import SlidePanelViewer from '../components/SlidePanelViewer';
// The inventory of panels that can occupy a `view:<id>` workbench tab. The
// viewer resolves ids through this registry and imports none of the panels, so
// this import is what puts the agents console, the language-server panel and the
// memory panel in front of it. Adding a full-centre view is one entry in
// `BUILT_IN_VIEW_TABS`, not an edit to the shell's render tree.
import { registerBuiltInViewTabs } from '../components/viewTabs/builtinViews';
import OnboardingOverlay from '../components/OnboardingOverlay';
import ThemePicker from '../components/ThemePicker';
import CommandPalette from '../components/command-palette/CommandPalette';
import { TasksPickModal } from '../components/tasks/TasksPickModal';
import { OutlinePanel } from '../components/panels/OutlinePanel';
import { ProjectContextSection } from '../components/panels/ProjectContextPanel';
import { useActiveFileSignal, useProjectContext } from '../hooks/useProjectContext';
import { setCommandRuntime, getCommand } from '../lib/commands/registry';
import { commandForChord, contributedBindings, type ResolvedBinding } from '../lib/extensions/keybindings';
import { DEFAULT_SHORTCUTS } from '../lib/keybindings/defaults';
import { syncExtensionCommands } from '../lib/extensions/commands';
import { syncExtensionLanguages } from '../lib/extensions/languages';
import { syncExtensionSnippets } from '../lib/extensions/snippets';
import { mergedExtensions, type MergedExtensions } from '../lib/extensions/api';
import { UnsavedWorkDialog } from '../components/UnsavedWorkDialog';
import { BottomDock } from '../features/terminal/BottomDock';
import HarnessSessionsBadge from '../components/HarnessSessionsBadge';
import Toasts from '../components/Toasts';
import GitPanel from '../components/GitPanel';
import DebugPanel from '../components/debug/DebugPanel';
import { listDirectory, writeFile, fsCreateFile, fsCreateDir, fsRenamePath, fsDeletePath } from '../lib/api/files';
import { monaco, pathToUri } from '../lib/editor/monacoSetup';
import { getLspClient } from '../lib/lsp/lspClient';
import {
  openAgentWindow,
  emitToAgentWindow,
  listenXw,
  shouldApplyOpenProject,
  XW_EVENTS,
  PENDING_OPEN_PROJECT_KEY,
} from '../lib/windowAgent';
import type { OpenProjectPayload } from '../lib/windowAgent';
import { getActiveSurface } from '../lib/surface';
import { useSurfaceSwitch } from '../lib/surfaceContext';
import { openVantaViewer } from '../lib/windowVantaViewer';
import { vantaShutdown } from '../lib/api/vanta';
import { disposeMonacoForPath } from '../components/editor/MonacoEditor';
import FileTreeContextMenu, {
  DeleteConfirmDialog,
  type FileTreeMenuState,
} from '../components/panels/FileTreeContextMenu';
import InsightsPanel, { type InsightTab } from '../components/cost/InsightsPanel';

// Runs at module load, before the first paint, so a `view:` tab restored from
// hot exit resolves to its panel on the render that first shows it. Idempotent:
// the registry write replaces, so HMR re-evaluating this module is harmless.
registerBuiltInViewTabs();

/* -- Panel ErrorBoundary -- */
class PanelErrorBoundary extends Component<
  { children: ReactNode; name: string; fallbackStyle?: CSSProperties },
  { error: string | null }
> {
  state = { error: null };
  static getDerivedStateFromError(e: Error) {
    return { error: e.message };
  }
  render() {
    if (this.state.error) {
      return (
        <div
          /* `fallbackStyle` is not cosmetic. This boundary replaces a panel, and a
             flex item with no width of its own resolves to min-content - so a rail
             that threw collapsed to a two-word sliver and read as "the rail
             vanished". Callers that own a fixed footprint pass it in so the
             fallback keeps the space the real panel was filling. */
          style={{
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            justifyContent: 'center',
            gap: 8,
            padding: 24,
            textAlign: 'center',
            minHeight: 100,
            ...this.props.fallbackStyle,
          }}
        >
          <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--error)' }}>
            {this.props.name} error
          </span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', wordBreak: 'break-all' }}>
            {this.state.error}
          </span>
          <button
            onClick={() => this.setState({ error: null })}
            style={{
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-dim)',
              background: 'var(--overlay-hover)',
              border: '1px solid var(--border-subtle)',
              borderRadius: 'var(--radius-sm)',
              padding: '4px 12px',
              cursor: 'pointer',
            }}
          >
            Retry
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

/* -- Indexing status polling -- */
function useIndexingPoller() {
  const p = useHaruStore((s) => s.currentProject);
  const ri = useHaruStore((s) => s.refreshIndexingStatus);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  useEffect(() => {
    if (!p?.path) return;
    ri();
    if (
      indexingStatus === 'idle' ||
      indexingStatus === 'Idle' ||
      indexingStatus === 'stopped' ||
      indexingStatus === 'Stopped'
    )
      return;
    const id = setInterval(() => {
      // The IDE stays mounted behind the ADE; status polling is pure UI work.
      // The backend keeps indexing either way, and the first tick after the
      // surface returns refreshes the displayed status.
      if (getActiveSurface() !== 'ide') return;
      ri();
    }, 2500);
    return () => clearInterval(id);
  }, [p?.path, indexingStatus, ri]);
}

/* -- Shared style shortcuts -- */

const sMuted = { fontSize: 'var(--font-xs)', color: 'var(--text-muted)' };

/* -- Plan approval banner -- */
function PlanApprovalBanner({ onApprove, onDismiss }: { onApprove: () => void; onDismiss: () => void }) {
  return (
    <motion.div
      initial={{ opacity: 0, y: -8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      exit={{ opacity: 0, y: -8, scale: 0.98 }}
      transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        flexShrink: 0,
        margin: '0 14px 6px',
        padding: '8px 12px',
        borderRadius: 'var(--radius-card)',
        background: 'color-mix(in srgb, var(--warning) 8%, var(--bg-panel))',
        border: '1px solid color-mix(in srgb, var(--warning) 30%, transparent)',
        boxShadow: 'var(--elevation-card)',
        fontFamily: FONTS.sans,
      }}
    >
      <motion.span
        animate={{ opacity: [0.5, 1, 0.5] }}
        transition={{ duration: 1.6, repeat: Infinity }}
        style={{
          width: 7,
          height: 7,
          borderRadius: 'var(--radius-circle)',
          background: 'var(--warning)',
          flexShrink: 0,
          boxShadow: '0 0 8px color-mix(in srgb, var(--warning) 60%, transparent)',
        }}
      />
      <span
        style={{
          flex: 1,
          minWidth: 0,
          fontSize: 'var(--font-xs)',
          color: 'var(--warning)',
          overflow: 'hidden',
          textOverflow: 'ellipsis',
          whiteSpace: 'nowrap',
        }}
      >
        Plan ready — review and approve to let Haru start making changes
      </span>
      <button
        type="button"
        onClick={onApprove}
        style={{
          flexShrink: 0,
          padding: '4px 12px',
          borderRadius: 'var(--radius-input)',
          border: 'none',
          background: 'var(--warning)',
          // Readable ink on the warning fill: the deep surface colour, not a
          // literal, so a light theme gets its own dark ink.
          color: 'var(--bg-deep)',
          fontFamily: FONTS.sans,
          fontSize: 'var(--font-xs)',
          fontWeight: 600,
          cursor: 'pointer',
          transition: 'opacity 0.15s',
        }}
        onMouseEnter={(e) => {
          e.currentTarget.style.opacity = '0.85';
        }}
        onMouseLeave={(e) => {
          e.currentTarget.style.opacity = '1';
        }}
      >
        Approve
      </button>
      <button
        type="button"
        onClick={onDismiss}
        style={{
          flexShrink: 0,
          padding: '4px 10px',
          borderRadius: 'var(--radius-input)',
          border: '1px solid var(--border)',
          background: 'transparent',
          color: 'var(--text-muted)',
          fontFamily: FONTS.sans,
          fontSize: 'var(--font-xs)',
          cursor: 'pointer',
          transition: 'background 0.15s, color 0.15s',
        }}
        onMouseEnter={(e) => {
          e.currentTarget.style.background = 'var(--bg-hover)';
          e.currentTarget.style.color = 'var(--text-main)';
        }}
        onMouseLeave={(e) => {
          e.currentTarget.style.background = 'transparent';
          e.currentTarget.style.color = 'var(--text-muted)';
        }}
      >
        Later
      </button>
    </motion.div>
  );
}

const FALLBACK_SHORTCUTS = DEFAULT_SHORTCUTS;

// Paths whose restored slide-panel tab content was already read from disk this
// session - a failed read is removed again so it can be retried.
const restoredTabContentLoaded = new Set<string>();

/**
 * Whether a path names a file on disk that `read_file` can serve. `view:` and
 * `clip:` tabs are virtual: their text lives in the tab entry itself, so asking
 * the backend for them would only produce a permanently failing read.
 */
function isRealFilePath(path: string): boolean {
  if (path.startsWith('view:') || path.startsWith('clip:')) return false;
  return /[/\\]/.test(path) && path.length > 1;
}

export default function AppShell() {
  const p = useHaruStore((s) => s.currentProject);
  const sp = useHaruStore((s) => s.setCurrentProject);
  const hp = useHaruStore((s) => s.projects);
  const shp = useHaruStore((s) => s.selectProject);
  const cdir = useStore((s) => s.currentDir);
  const profile = useStore((s) => s.profile);
  const fileTreeDir = p?.path || cdir;
  const surfaceSwitch = useSurfaceSwitch();
  // This shell can be mounted but hidden behind the ADE. Panel sizing/observer
  // work is pure UI, so it is skipped while hidden and re-applied on return.
  const surfaceActive = !surfaceSwitch || surfaceSwitch.surface === 'ide';

  const [showSettings, setShowSettings] = useState(false);
  const [trusting, setTrusting] = useState(false);
  const [showOnboarding, setShowOnboarding] = useState(() => !profile?.hasOnboarded);
  const [showExitDialog, setShowExitDialog] = useState(false);
  const [showThemePicker, setShowThemePicker] = useState(false);
  const [input, setInput] = useState('');
  // The open view, plus the last non-null view an expand should restore. Both
  // survive a reload; a null active panel is persisted explicitly so a stale
  // wide layout cannot reopen an empty pane.
  const { activePanel, setActivePanel, restorePanel } = useToolPanel();
  const [panelAnimating, setPanelAnimating] = useState(false);
  /** Placement is a property of the view, not a mode the user toggles.
   *  Git and Memory own the workbench; every other view lives in the sidebar. */
  const fullView =
    activePanel === 'git' || activePanel === 'memory' || activePanel === 'database' || activePanel === 'docker';
  /** Which segment of the Insights panel the rail opened last. */
  const [insightTab, setInsightTab] = useState<InsightTab>('impact');
  /* `activePanel` is local state, but `leftSidebarCollapsed` is persisted and
     is what the editor subscribes to in order to relayout once the panel has
     finished animating (MonacoEditor.tsx ~1670). Nothing ever wrote it, so that
     subscription was dead and the persisted blob described a UI state nothing
     could produce. Mirroring the one local truth into it makes both honest. */
  useEffect(() => {
    useStore.getState().setLeftSidebarCollapsed(activePanel === null);
  }, [activePanel]);
  const rightPanelOpen = useStore((s) => s.rightPanelOpen);
  const setRightPanelOpen = useStore((s) => s.setRightPanelOpen);
  const terminalVisible = useStore((s) => s.terminalVisible);
  const setTerminalVisible = useStore((s) => s.setTerminalVisible);
  const terminalFullscreen = useStore((s) => s.terminalFullscreen);
  const setTerminalFullscreen = useStore((s) => s.setTerminalFullscreen);
  const [planPending, setPlanPending] = useState<string | null>(null);
  /** True while a rail click is programmatically restoring the tool panel. */
  const openingPanelRef = useRef(false);
  /** One timer for the shared open/close transition on all three shell panes. */
  const panelAnimTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const startPanelAnimation = useCallback(() => {
    setPanelAnimating(true);
    if (panelAnimTimerRef.current) clearTimeout(panelAnimTimerRef.current);
    panelAnimTimerRef.current = setTimeout(() => setPanelAnimating(false), 420);
  }, []);
  useEffect(
    () => () => {
      if (panelAnimTimerRef.current) clearTimeout(panelAnimTimerRef.current);
    },
    [],
  );

  /* â”€â”€ Resizable panel handles (react-resizable-panels) â”€â”€ */
  const toolPanelRef = usePanelRef();
  const chatPanelRef = usePanelRef();
  const terminalPanelRef = usePanelRef();
  const editorPanelRef = usePanelRef();
  // Versioned storage over the same physical keys the library used before, so
  // an existing user layout is migrated rather than reset.
  const mainLayoutStorage = useMemo(
    () =>
      createLayoutStorage({
        base: localStorage,
        region: IDE_MAIN_REGION_SPEC,
        preset: IDE_LAYOUT.id,
      }),
    [],
  );
  const centerLayoutStorage = useMemo(
    () =>
      createLayoutStorage({
        base: localStorage,
        region: IDE_CENTER_REGION_SPEC,
        preset: IDE_LAYOUT.id,
      }),
    [],
  );
  const mainLayout = useDefaultLayout({ id: IDE_MAIN_REGION_SPEC.id, storage: mainLayoutStorage });
  const centerLayout = useDefaultLayout({ id: IDE_CENTER_REGION_SPEC.id, storage: centerLayoutStorage });

  // A hidden surface measures 0x0, and the resizable library reports that as a
  // real layout change - which would persist a collapsed layout over the user's
  // saved one. Writes are therefore gated on the IDE being the visible surface
  // and on the layout not being degenerate.
  const surfaceActiveRef = useRef(surfaceActive);
  useEffect(() => {
    surfaceActiveRef.current = surfaceActive;
  }, [surfaceActive]);
  const persistLayout = useCallback(
    (layout: Record<string, number>, save: (layout: Record<string, number>) => void) => {
      if (!shouldPersistLayout(layout, surfaceActiveRef.current)) return;
      save(layout);
    },
    [],
  );

  const activePanelRef = useRef<SidebarItem | null>(activePanel);
  useEffect(() => {
    activePanelRef.current = activePanel;
  });
  const fullViewRef = useRef(fullView);
  useEffect(() => {
    fullViewRef.current = fullView;
  }, [fullView]);

  // Docked views open the side panel; full views collapse it to the rail so
  // the content owns the centre. A sidebar view can never expand. The class is
  // committed one frame before the size change so the CSS transition catches
  // the new flex basis instead of snapping.
  useEffect(() => {
    if (!surfaceActive) return;
    const handle = toolPanelRef.current;
    if (!handle) return;
    startPanelAnimation();
    const frame = requestAnimationFrame(() => {
      const size = handle.getSize().inPixels;
      if (!activePanel || fullView) {
        if (!handle.isCollapsed() && size > 61) handle.collapse();
      } else if (handle.isCollapsed() || size <= 61) {
        // A persisted 60px layout is a valid "rail only" state but is not always
        // reported as collapsed by the resizable library. Restore it explicitly.
        openingPanelRef.current = true;
        if (handle.isCollapsed()) handle.expand();
        handle.resize(TOOL_PANEL_DEFAULT_WIDTH);
        window.setTimeout(() => {
          openingPanelRef.current = false;
        }, 260);
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [activePanel, fullView, toolPanelRef, startPanelAnimation, surfaceActive]);

  // Escape closes a full view. Header and footer stay part of the workspace.
  useEffect(() => {
    if (!fullView) return;
    const onKey = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'ide') return;
      if (e.key === 'Escape') setActivePanel(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [fullView, setActivePanel]);

  const wasFullscreenRef = useRef(false);
  useEffect(() => {
    if (!surfaceActive) return;
    if (!terminalVisible && terminalFullscreen) {
      setTerminalFullscreen(false);
      return;
    }
    const editor = editorPanelRef.current;
    const terminal = terminalPanelRef.current;
    if (!editor || !terminal) return;
    if (terminalFullscreen) {
      if (!terminalVisible) setTerminalVisible(true);
      const total = editor.getSize().inPixels + terminal.getSize().inPixels;
      if (!editor.isCollapsed()) editor.collapse();
      terminal.resize(Math.max(320, total));
      wasFullscreenRef.current = true;
    } else if (wasFullscreenRef.current) {
      wasFullscreenRef.current = false;
      if (editor.isCollapsed()) editor.expand();
      // Do not resurrect a terminal the user hid while maximized: only restore
      // the dock height when the dock is actually visible.
      if (terminalVisible) terminal.resize(220);
      else terminal.collapse();
    }
  }, [
    terminalFullscreen,
    terminalVisible,
    setTerminalFullscreen,
    setTerminalVisible,
    editorPanelRef,
    terminalPanelRef,
    surfaceActive,
  ]);

  const rightPanelOpenRef = useRef(rightPanelOpen);
  useEffect(() => {
    rightPanelOpenRef.current = rightPanelOpen;
  });
  const terminalVisibleRef = useRef(terminalVisible);
  useEffect(() => {
    terminalVisibleRef.current = terminalVisible;
  });

  useEffect(() => {
    if (!surfaceActive) return;
    const handle = terminalPanelRef.current;
    if (!handle) return;
    startPanelAnimation();
    const frame = requestAnimationFrame(() => {
      if (terminalVisible && handle.isCollapsed()) handle.expand();
      if (!terminalVisible && !handle.isCollapsed()) handle.collapse();
    });
    return () => cancelAnimationFrame(frame);
  }, [terminalVisible, terminalPanelRef, startPanelAnimation, surfaceActive]);

  // Chat: inline dock card on wide windows, floating overlay under 900px
  const { width: windowWidth } = useWindowChrome();
  const chatAsOverlay = windowWidth < 900;

  useEffect(() => {
    if (!surfaceActive) return;
    const handle = chatPanelRef.current;
    if (!handle) return;
    startPanelAnimation();
    const frame = requestAnimationFrame(() => {
      const shouldShow = rightPanelOpen && !chatAsOverlay;
      if (shouldShow && handle.isCollapsed()) handle.expand();
      if (!shouldShow && !handle.isCollapsed()) handle.collapse();
    });
    return () => cancelAnimationFrame(frame);
  }, [rightPanelOpen, chatAsOverlay, chatPanelRef, startPanelAnimation, surfaceActive]);

  // Chords contributed by enabled extensions, for the handler below.
  //
  // Held in state rather than read at keystroke time because the read is a Tauri
  // invoke and a key handler cannot await one. Loaded once on mount and again
  // whenever the palette opens (which is when a user who just installed an
  // extension is most likely to try its chord).
  const [extensionBindings, setExtensionBindings] = useState<ResolvedBinding[]>([]);
  const loadExtensionBindings = useCallback(() => {
    let cancelled = false;
    // The commands an extension contributes are registered into the same
    // registry the palette reads, and the handler below resolves a chord through
    // it. Registering them here as well as in `CommandPalette` is what makes a
    // chord work on the very first press: without it, `getCommand` misses
    // until the palette happens to have been opened once this session, and the
    // binding is silently dead. `syncExtensionCommands` never rejects.
    void syncExtensionCommands((message) => useStore.getState().addNotification(message, 'info'));
    // Languages and snippets are registered into monaco, which has no reload-on-
    // demand: they have to be applied on the same refresh as everything else, and
    // both syncs are idempotent so re-running them on every palette open costs a
    // manifest read and nothing more. Both never reject.
    void syncExtensionLanguages();
    void syncExtensionSnippets();
    // An extension can contribute an LSP server. The backend already merges it
    // into `lsp_list_servers`; this re-read is what makes it startable without
    // a window reload after the user enables the extension.
    void getLspClient()
      .refreshConfigs()
      .catch(() => {
        /* keep the old registry */
      });
    void (async () => {
      try {
        const merged: MergedExtensions = await mergedExtensions();
        if (!cancelled) setExtensionBindings(contributedBindings(merged));
      } catch {
        // No bindings is the correct fallback: an extension that cannot be read
        // contributes nothing, and HARU's own shortcuts are unaffected.
        if (!cancelled) setExtensionBindings([]);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const extensionBindingsRef = useRef<ResolvedBinding[]>([]);
  extensionBindingsRef.current = extensionBindings;

  useEffect(() => loadExtensionBindings(), [loadExtensionBindings]);
  useEffect(() => {
    const reload = () => loadExtensionBindings();
    window.addEventListener('haru:command-palette', reload);
    return () => window.removeEventListener('haru:command-palette', reload);
  }, [loadExtensionBindings]);

  // Global keyboard shortcut handler — works anywhere, uses capture phase
  //
  // `[]` deps, so the bindings are read through a ref: the handler is installed
  // once and must see whatever the latest load produced.
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      // The primary window can host both surfaces; only the visible IDE may
      // answer the IDE's global shortcuts.
      if (getActiveSurface() !== 'ide') return;
      const tag = (e.target as HTMLElement)?.tagName?.toLowerCase();
      const isEditable = (e.target as HTMLElement)?.isContentEditable;
      const isInput = tag === 'input' || tag === 'textarea' || tag === 'select' || isEditable;

      // Allow typing normally in text fields unless a Modifier key (Ctrl/Cmd/Alt) or Escape is pressed
      if (isInput && !e.ctrlKey && !e.metaKey && !e.altKey && e.key !== 'Escape') {
        return;
      }

      const userShortcuts = useStore.getState().shortcuts || {};
      const shortcuts = { ...FALLBACK_SHORTCUTS, ...userShortcuts };

      const match = (s: string) => {
        if (!s) return false;
        const parts = s.toLowerCase().split('+');
        const needCtrl = parts.includes('ctrl') || parts.includes('cmd') || parts.includes('meta');
        const needShift = parts.includes('shift');
        const needAlt = parts.includes('alt');
        const targetKey = parts.filter((p) => !['ctrl', 'shift', 'alt', 'meta', 'cmd', 'win'].includes(p)).join('+');

        const hasCtrl = e.ctrlKey || e.metaKey;
        if (hasCtrl !== needCtrl || e.shiftKey !== needShift || e.altKey !== needAlt) return false;

        const eventKey = e.key ? e.key.toLowerCase() : '';
        const eventCode = e.code
          ? e.code
              .toLowerCase()
              .replace(/^key/, '')
              .replace(/^digit/, '')
          : '';

        if (targetKey === '`' || targetKey === '~' || targetKey === 'backquote' || targetKey === '') {
          return eventKey === '`' || eventKey === '~' || eventCode === 'backquote' || e.code === 'Backquote';
        }
        if (targetKey === 'tab') {
          return eventKey === 'tab' || e.code === 'Tab';
        }
        if (targetKey === 'escape' || targetKey === 'esc') {
          return eventKey === 'escape' || e.code === 'Escape';
        }

        return eventKey === targetKey || eventCode === targetKey;
      };

      const store = useStore.getState();

      // HARU's own shortcuts come first, and they are the whole precedence
      // chain: `shortcuts` is the persisted user override spread over
      // FALLBACK_SHORTCUTS, so a user's rebinding wins over the default and both
      // win over anything an extension declares. Extension chords are consulted
      // only after every one of them has failed to match, which is the entire
      // point of decision 6 in `docs/EXTENSIONS.md` — "extensions can add, not
      // subtract". Checked first (as this once was), a manifest declaring
      // `ctrl+shift+p` would have captured the command palette.
      if (match(shortcuts.toggleTerminal)) {
        e.preventDefault();
        e.stopPropagation();
        store.setTerminalVisible(!store.terminalVisible);
      } else if (match(shortcuts.toggleRightPanel)) {
        e.preventDefault();
        e.stopPropagation();
        store.setRightPanelOpen(!store.rightPanelOpen);
      } else if (match(shortcuts.toggleLeftSidebar)) {
        e.preventDefault();
        e.stopPropagation();
        if (activePanelRef.current) setActivePanel(null);
        else restorePanel();
      } else if (match(shortcuts.toggleGit)) {
        e.preventDefault();
        e.stopPropagation();
        setActivePanel('git');
      } else if (match(shortcuts.toggleFileTree)) {
        e.preventDefault();
        e.stopPropagation();
        setActivePanel('files');
      } else if (match(shortcuts.commandDeck)) {
        e.preventDefault();
        e.stopPropagation();
        window.dispatchEvent(new CustomEvent('haru:focus-input'));
      } else if (match(shortcuts.quickOpen)) {
        e.preventDefault();
        e.stopPropagation();
        window.dispatchEvent(new CustomEvent('haru:quick-open'));
      } else if (match(shortcuts.commandPalette)) {
        e.preventDefault();
        e.stopPropagation();
        window.dispatchEvent(new CustomEvent('haru:command-palette'));
      } else if (match(shortcuts.search)) {
        e.preventDefault();
        e.stopPropagation();
        store.setBottomDockTab('search');
        store.setTerminalVisible(true);
      } else if (match(shortcuts.problems)) {
        e.preventDefault();
        e.stopPropagation();
        store.setBottomDockTab('problems');
        store.setTerminalVisible(true);
      } else if (match(shortcuts.settings)) {
        e.preventDefault();
        e.stopPropagation();
        setShowSettings(true);
      } else if (match(shortcuts.nextTab) || match(shortcuts.prevTab)) {
        const forward = match(shortcuts.nextTab);
        const pane = store.slidePanes.find((p) => p.id === store.focusedPaneId) ?? store.slidePanes[0];
        const tabs = pane?.tabs ?? [];
        if (pane && tabs.length > 0) {
          e.preventDefault();
          e.stopPropagation();
          const current = pane.active ? tabs.indexOf(pane.active) : -1;
          const step = forward ? 1 : -1;
          const next = tabs[(current + step + tabs.length) % tabs.length];
          store.setActiveInPane(pane.id, next);
        }
      } else if (match(shortcuts.closeTab)) {
        const pane = store.slidePanes.find((p) => p.id === store.focusedPaneId) ?? store.slidePanes[0];
        if (pane?.active) {
          e.preventDefault();
          e.stopPropagation();
          store.closeSlidePanelTab(pane.active);
        }
      } else if (match(shortcuts.newTab)) {
        e.preventDefault();
        e.stopPropagation();
        setActivePanel('files');
        // The file-tree panel owns the draft state; the shell only asks it to
        // start a file in the project root.
        window.dispatchEvent(new CustomEvent('haru:new-file'));
      } else if (match(shortcuts.newSessionTab)) {
        e.preventDefault();
        e.stopPropagation();
        void getCommand('haru.new-session')?.run();
      } else if (match(shortcuts.listShells)) {
        e.preventDefault();
        e.stopPropagation();
        window.dispatchEvent(new CustomEvent('haru:list-shells'));
      } else if (match(shortcuts.reload)) {
        e.preventDefault();
        e.stopPropagation();
        window.location.reload();
      } else if (
        match(shortcuts.clearTerm) &&
        // Ctrl+Shift+K is Monaco's Delete Line. Clearing the terminal is only
        // correct when the terminal owns the keystroke; intercepting it from
        // the editor is how a standard editing command silently disappears.
        !!(e.target as HTMLElement | null)?.closest?.('.xterm')
      ) {
        e.preventDefault();
        e.stopPropagation();
        if (store.activeTerminalTabId) {
          window.dispatchEvent(new CustomEvent('haru:clear-terminal', { detail: store.activeTerminalTabId }));
        }
      } else if (match(shortcuts.themePicker)) {
        e.preventDefault();
        e.stopPropagation();
        setShowThemePicker(true);
      } else {
        // Last in the chain, and last by construction: everything HARU binds is
        // tested above, so this can only ever fire on a chord nothing else owns.
        const extensionBinding = commandForChord(extensionBindingsRef.current, {
          ctrlKey: e.ctrlKey,
          metaKey: e.metaKey,
          shiftKey: e.shiftKey,
          altKey: e.altKey,
          key: e.key,
          code: e.code,
        });
        if (extensionBinding) {
          e.preventDefault();
          e.stopPropagation();
          // A chord can name a command that is not in the registry — a manifest
          // typo, or a keybinding whose extension was disabled since the last
          // load. Saying so beats swallowing the keystroke with no output.
          const command = getCommand(extensionBinding.command);
          if (command) void command.run();
          else {
            store.addNotification(
              `The extension '${extensionBinding.extension_id}' binds ${extensionBinding.key} to ` +
                `'${extensionBinding.command}', which is not a registered command.`,
              'error',
            );
          }
        }
      }
    };

    window.addEventListener('keydown', handleKeyDown, true);
    return () => window.removeEventListener('keydown', handleKeyDown, true);
  }, [restorePanel, setActivePanel]);


useIndexingPoller();
  useEffect(() => {
    useHaruStore.getState().loadProjects();
  }, []);

  // Scan for provider-stage turns left running by a previous process. This
  // launch call passes `auto: true`, so it is consent-based: the backend
  // settles every eligible claim (tools-stage included — the workspace may be
  // half-written) for review and starts nothing; the ADE offers Resume.
  const recoveryRan = useRef(false);
  const projectPaths = useHaruStore((s) => s.projects.map((p) => p.path).join('\n'));
  useEffect(() => {
    if (recoveryRan.current || !projectPaths) return;
    recoveryRan.current = true;
    for (const dir of projectPaths.split('\n').filter(Boolean)) {
      void harnessRecoverTurns(dir, undefined, true).catch(() => {
        /* recovery is best-effort; a damaged project DB must not block boot */
      });
    }
  }, [projectPaths]);

  // Put the BYOK key back in memory at boot.
  //
  // It used to come from the persisted profile, and before that from a
  // `localStorage['haru-providers']` blob that nothing writes any more, so this
  // effect had been dead code for some time. The key is now fetched from the
  // backend's encrypted credential store and never written back to disk - so the
  // BYOK path keeps working across reloads without a plaintext copy surviving in
  // `localStorage`.
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const profile = useStore.getState().profile;
        if (profile?.aiEditApiKey) return;
        // Prefer the provider the user already marked primary; otherwise take
        // the first one that actually has a key stored.
        const stored = await providerList();
        if (cancelled || stored.length === 0) return;
        const primary =
          stored.find((p) => p.provider === profile?.aiEditApiProvider && p.has_key) ?? stored.find((p) => p.has_key);
        if (!primary) return;
        const key = await providerGetKey(primary.provider);
        if (cancelled || !key) return;
        useStore.getState().setProfile({
          aiEditApiKey: key,
          aiEditApiProvider: primary.provider,
        });
      } catch {
        /* no backend (tests / plain browser) or no stored credential */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  // Initialize LSP system early
  useEffect(() => {
    useLspStore
      .getState()
      .init()
      .catch(() => {});
  }, []);

  // Project-open context pipeline. It lives here, not inside the files panel,
  // because it must run for every project open - including when the panel is
  // collapsed or showing git - so the first file open finds warm language
  // servers. The panel only reads the state.
  const projectContext = useProjectContext(p?.path || null);
  // Tell the indexer which file the user is looking at, so it is indexed ahead
  // of the rest of the queue.
  useActiveFileSignal();

  // Command-palette runtime: capabilities only AppShell owns (local side-panel
  // state + theme picker visibility), consumed by seeded palette commands.
  useEffect(() => {
    setCommandRuntime({
      toggleSidePanel: (item) => {
        if (activePanelRef.current === item) {
          setActivePanel(null);
        } else {
          setActivePanel(item);
        }
      },
      openThemePicker: () => setShowThemePicker(true),
    });
  }, [setActivePanel]);

  // Agent-window → IDE bridge: focus the thread's project (and optionally a
  // file) before the user sees the editor. A newly created webview may not have
  // its listeners yet, so the same payload is also left in a shared key for the
  // boot path below.
  const pendingOpenProjectRef = useRef<OpenProjectPayload | null>(null);
  const applyOpenProject = useCallback((payload: OpenProjectPayload | null | undefined) => {
    if (!payload?.dir) return;
    const state = useHaruStore.getState();
    // A window-switch handoff may fill an empty hub, but it must never replace
    // a workspace the person already has open (with its tabs and unsaved work).
    // Clear the stored copy too, so the same ignored handoff cannot resurface
    // on a later launch.
    if (!shouldApplyOpenProject(payload, state.currentProject?.path)) {
      pendingOpenProjectRef.current = null;
      try {
        localStorage.removeItem(PENDING_OPEN_PROJECT_KEY);
      } catch {
        /* ignore */
      }
      return;
    }
    const project = state.projects.find((p) => p.path === payload.dir);
    if (!project) {
      pendingOpenProjectRef.current = payload;
      return;
    }
    pendingOpenProjectRef.current = null;
    try {
      localStorage.removeItem(PENDING_OPEN_PROJECT_KEY);
    } catch {
      /* ignore */
    }
    // A worktree is opened as an ephemeral workspace: every IDE surface
    // (tree, Monaco, LSP, terminal, sandbox scope) must point at the checkout
    // the agent wrote, not the base checkout. It is intentionally not added
    // to the saved project list.
    const target = payload.worktree
      ? {
          ...project,
          ...worktreeProjectMetadata(project, payload.worktree),
        }
      : project;
    if (
      state.currentProject?.path !== target.path ||
      state.currentProject?.policyRoot !== target.policyRoot
    ) {
      state.setCurrentProject(target);
      useStore.getState().setCurrentDir(target.path);
    }
    // A worktree project's `path` stays the checkout; its preference is read
    // from `policyRoot` (the base project) and registered under the checkout
    // root. Apply it now so the first LSP start and managed starts use the base
    // override; the base project's entry is never touched.
    applyLspAutoInstallPolicy();
    if (payload.path) {
      const path = payload.path;
      window.setTimeout(() => {
        void useStore.getState().openFile(path);
      }, 80);
    }
  }, []);

  useEffect(() => {
    // Register the listener BEFORE draining the stored handoff. The sender
    // writes the key first and then emits, so a fresh IDE can be focused
    // between either step: if the event lands after `listen` resolves it is
    // applied directly; if it lands before, the key is still there to drain.
    // Draining first used to leave a gap where the key was gone and the
    // listener was not attached yet, silently losing the open request.
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const onDomOpenProject = (event: Event) => {
      const payload = (event as CustomEvent<OpenProjectPayload>).detail;
      if (payload?.dir) applyOpenProject(payload);
    };
    window.addEventListener(XW_EVENTS.openProject, onDomOpenProject);
    void listenXw<OpenProjectPayload>(XW_EVENTS.openProject, ({ payload }) => {
      applyOpenProject(payload);
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {
        /* keep booting; the stored handoff below still applies */
      })
      .finally(() => {
        if (disposed) return;
        try {
          const raw = localStorage.getItem(PENDING_OPEN_PROJECT_KEY);
          if (raw) {
            localStorage.removeItem(PENDING_OPEN_PROJECT_KEY);
            applyOpenProject(JSON.parse(raw) as OpenProjectPayload);
          }
        } catch {
          /* malformed handoff: ignore it rather than blocking boot */
        }
      });
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener(XW_EVENTS.openProject, onDomOpenProject);
    };
  }, [applyOpenProject]);

  // Projects load asynchronously; apply a handoff that arrived first.
  useEffect(() => {
    if (pendingOpenProjectRef.current && hp.length > 0) {
      applyOpenProject(pendingOpenProjectRef.current);
    }
  }, [hp, applyOpenProject]);

  // Unsaved-work exit guard: intercept the window close request once and
  // raise the dialog instead of losing dirty editor buffers.
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    try {
      getCurrentWindow()
        .onCloseRequested((event) => {
          if (useStore.getState().dirtyFiles.length > 0) {
            event.preventDefault();
            setShowExitDialog(true);
          }
        })
        .then((fn) => {
          unlisten = fn;
        })
        .catch(() => {});
    } catch {
      /* not running inside a Tauri window */
    }
    return () => {
      unlisten?.();
    };
  }, []);

  // Restored-tab content loader. Slide-panel text content IS persisted now
  // (hot exit - see the persist partialize in store/index.ts), so this only has
  // to cover the two holes that leaves: a legacy entry persisted before v7, and
  // a buffer the size caps stripped. A failed read is NOT memoised, so a
  // transient error cannot permanently blank a tab, and the loader re-arms on
  // project change and on every tab-list change so a tab opened later still
  // gets hydrated.
  useEffect(() => {
    const projectPath = p?.path;
    if (!projectPath) return;
    let cancelled = false;
    let running = false;

    const run = async () => {
      if (running || cancelled) return;
      running = true;
      try {
        for (;;) {
          const st = useStore.getState();
          // No dirty check here on purpose: `pending` already means the tab has
          // no stored text, and a dirty buffer only reaches that state when the
          // size caps dropped its hot-exit copy - in which case disk is still
          // better than a blank tab. The in-flight guard below stops the read
          // from overwriting a buffer the user started typing into meanwhile.
          const pending = (st.slidePanelTabs || []).filter(
            (t) =>
              t.kind === 'text' &&
              typeof t.content !== 'string' &&
              !restoredTabContentLoaded.has(t.path) &&
              isRealFilePath(t.path),
          );
          if (pending.length === 0) return;
          for (const tab of pending) {
            if (cancelled) return;
            restoredTabContentLoaded.add(tab.path);
            try {
              const content = await invoke<string>('read_file', { path: tab.path });
              if (cancelled) return;
              // The user may have started typing into this tab while the read
              // was in flight; the model then holds text the disk does not.
              if (useStore.getState().dirtyFiles.includes(tab.path)) return;
              useStore.getState().setSlidePanelTabContent(tab.path, content);
            } catch {
              // Forget the attempt so a later pass (project switch, re-open)
              // can retry instead of leaving the tab blank for the session.
              restoredTabContentLoaded.delete(tab.path);
            }
          }
        }
      } finally {
        running = false;
      }
    };

    void run();
    const unsub = useStore.subscribe((s, prev) => {
      if (s.slidePanelTabs === prev.slidePanelTabs) return;
      void run();
    });
    return () => {
      cancelled = true;
      unsub();
    };
  }, [p?.path]);

  useEffect(() => {
    if (p?.path) {
      // Set the working directory immediately so panels (file tree, memory,
      // git, preview) never sit on a stale or empty dir while sessions load.
      // setCurrentDir schedules the coalesced refreshGit pipeline itself.
      useStore.getState().setCurrentDir(p.path);
      // Indexing starts unconditionally - it must never depend on session
      // loading succeeding (a failed session load used to silently skip it).
      useHaruStore.getState().startIndexing();
      // Seed the live mirrors for the newly active project.
      void useAgentRunStore.getState().refreshProject(p.path);
      void useWorldStore.getState().apply(p.path);
      // Open Vanta for the project. Everything else in the vanta_* surface
      // answers "unavailable" until this resolves, so it must not depend on
      // indexing or session loading succeeding — same reasoning as above.
      void useVantaStore.getState().open(p.path);
    } else {
      // No project is active any more: release the Vanta service (and with it
      // the whole in-memory index) instead of leaving it resident for the rest
      // of the session. The store file on disk is untouched.
      const vantaDir = useVantaStore.getState().dir;
      if (vantaDir) void vantaShutdown(vantaDir);
      useWorldStore.getState().clear();
      useVantaStore.getState().close();
    }
  }, [p?.path]);

  /* -- Agent execution -- */
  // The canonical IDE chat owns sending now. Keep the legacy busy flag
  // cleared when a task settles; no second history or stream controller lives
  // in the shell.
  const stopRun = useCallback(() => {
    useStore.setState({ pilotChatBusy: false });
  }, []);

  const handleSelectDirectory = async () => {
    try {
      const sel = await open({ directory: true, multiple: false, title: 'Select Workspace' });
      if (sel && typeof sel === 'string') {
        const ex = hp.find((x) => x.path === sel);
        if (ex) await shp(ex);
        else {
          const pr = await useHaruStore.getState().addProject(sel);
          await shp(pr);
        }
      }
    } catch {
      /* best-effort */
    }
  };

  const handleSidebarSelect = useCallback((item: SidebarItem) => {
    if (item === 'agents') {
      useAgentRunStore.getState().clearFinished();
      void openAgentWindow();
    } else if (item === 'vanta') {
      // A separate window rather than a dock panel: the inspector reads the
      // whole index and wants the room, and VANTA is a per-project engine whose
      // store the main window already holds open.
      void openVantaViewer(useHaruStore.getState().currentProject?.path ?? null);
    } else if (activePanelRef.current === item) {
      setActivePanel(null);
    } else {
      // Placement comes from the view itself (Git/Memory are full view,
      // everything else docks), so switching views never leaves a stale mode.
      setActivePanel(item);
    }
  }, [setActivePanel]);

  useEffect(() => {
    const h = (e: Event) => {
      if (getActiveSurface() !== 'ide') return;
      const detail = (e as CustomEvent).detail || {};
      if (!detail.prompt) return;
      setInput(detail.prompt);
      if (detail.send) {
        // The canonical IDE composer owns sending. This event used to call the
        // legacy `pilotChatHistory` submit path; forwarding it keeps the single
        // canonical thread as the only sender.
        window.dispatchEvent(
          new CustomEvent('haru:canonical-agent-send', {
            detail: { prompt: detail.prompt, send: true },
          }),
        );
      }
    };
    window.addEventListener('haru:agent-suggestion', h);
    const h2 = (e: Event) => {
      const { code, language, title } = (e as CustomEvent).detail || {};
      if (code) {
        const ext = extFromLang(language || '');
        const virtualPath = `clip:${title?.replace(/\s+/g, '_') || 'snippet'}.${ext}`;
        useStore.setState((s) => ({
          slidePanelOpen: true,
          slidePanelTabs: [
            ...s.slidePanelTabs,
            { path: virtualPath, name: title || 'Snippet', kind: 'text' as const, content: code },
          ],
          slidePanelActiveTab: virtualPath,
        }));
      }
    };
    window.addEventListener('haru:open-code', h2 as EventListener);
    const hGit = () => {
      setActivePanel('git');
    };
    window.addEventListener('haru:open-git', hGit);
    const hTree = () => {
      setActivePanel('files');
    };
    window.addEventListener('haru:open-file-tree', hTree);
    // Insights hosts blast radius, cost, branches and session rewind. The rail
    // item opens it; this event lets a command or a chat action jump straight to
    // one segment (`{ tab: 'impact' | 'cost' | 'branches' | 'rewind' }`).
    const hInsights = (e: Event) => {
      const detail = (e as CustomEvent<{ tab?: InsightTab }>).detail || {};
      if (detail.tab) setInsightTab(detail.tab);
      setActivePanel('insight');
    };
    window.addEventListener('haru:open-insights', hInsights);
    // Debug: programmatic open (startDebugging helper / future F5 command).
    const hDebug = () => {
      setActivePanel('debug');
    };
    window.addEventListener('haru:open-debug-panel', hDebug);
    const hSettings = () => {
      setShowSettings(true);
    };
    window.addEventListener('haru:open-settings', hSettings);
    // Fresh-session model: Ctrl+T / "+" hands off to the standalone agent
    // window and asks it to start a new conversation.
    const hNewSession = () => {
      void openAgentWindow().then((ok) => {
        if (ok) void emitToAgentWindow(XW_EVENTS.newConversation);
      });
    };
    window.addEventListener('haru:new-session', hNewSession);
    const hOpenAgentWorkspace = () => {
      void openAgentWindow();
    };
    // Documented in UI_STYLE_GUIDE Appendix A as the third reach for the
    // standalone window (the other two being the titlebar Agent button and
    // `haru:new-session`); nothing dispatched it until now.
    window.addEventListener('haru:open-agent-workspace', hOpenAgentWorkspace);
    return () => {
      window.removeEventListener('haru:agent-suggestion', h);
      window.removeEventListener('haru:open-code', h2 as EventListener);
      window.removeEventListener('haru:open-git', hGit);
      window.removeEventListener('haru:open-file-tree', hTree);
      window.removeEventListener('haru:open-insights', hInsights);
      window.removeEventListener('haru:open-debug-panel', hDebug);
      window.removeEventListener('haru:open-settings', hSettings);
      window.removeEventListener('haru:new-session', hNewSession);
      window.removeEventListener('haru:open-agent-workspace', hOpenAgentWorkspace);
    };
  }, [setActivePanel]);

  // Subscribe the haruStore to backend indexing events once on mount.
  useEffect(() => {
    useHaruStore.getState().initIndexingEvents();
    void useWorldStore.getState().init();
  }, []);

  // A finished index pass means new sub-agent/memory rows may exist - re-read
  // the project's persisted agent runs.
  useEffect(() => {
    return globalEventBus.on('indexing-done', () => {
      const dir = useHaruStore.getState().currentProject?.path;
      if (dir) void useAgentRunStore.getState().refreshProject(dir);
    });
  }, []);

  // Theme broadcast ? standalone agent window: watch the same ui-theme slice
  // keys monacoSetup's THEME_SLICE_KEYS watches, debounce, then emit. The
  // agent window re-applies from persisted localStorage on receipt.
  useEffect(() => {
    const THEME_KEYS = [
      'theme',
      'themeMode',
      'darkThemeId',
      'lightThemeId',
      'customDarkTheme',
      'customLightTheme',
    ] as const;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const unsub = useStore.subscribe((s, prev) => {
      if (!THEME_KEYS.some((key) => s[key] !== prev[key])) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        void emitToAgentWindow(XW_EVENTS.themeChanged, {
          themeMode: s.themeMode,
          theme: s.theme,
          darkThemeId: s.darkThemeId,
          lightThemeId: s.lightThemeId,
          customDarkTheme: s.customDarkTheme,
          customLightTheme: s.customLightTheme,
        });
      }, 150);
    });
    return () => {
      unsub();
      if (timer) clearTimeout(timer);
    };
  }, []);

  // Harness task lifecycle events: plan-first tasks pause until approved;
  // finished tasks refresh the thread + titlebar task count.
  useEffect(() => {
    const unsubPlan = globalEventBus.on<{ session_id?: string }>('agent-stream:plan_pending', (ev) => {
      if (ev?.session_id) setPlanPending(ev.session_id);
    });
    // The gate can also settle elsewhere (auto-approve, another surface, a
    // rejection): clear the banner instead of leaving a stale prompt.
    const clearPendingPlan = (ev?: { session_id?: string }) => {
      setPlanPending((current) =>
        !ev?.session_id || !current || current === ev.session_id ? null : current,
      );
    };
    const unsubPlanApproved = globalEventBus.on<{ session_id?: string }>(
      'agent-stream:plan_approved',
      clearPendingPlan,
    );
    const unsubPlanRejected = globalEventBus.on<{ session_id?: string }>(
      'agent-stream:plan_rejected',
      clearPendingPlan,
    );
    const unsubDone = globalEventBus.on<{ session_id?: string }>('agent-stream:task_done', () => {
      useStore.setState({ harnessSessionId: null });
      stopRun();
      window.dispatchEvent(new CustomEvent('haru:task-refresh'));
    });
    const unsubFinish = globalEventBus.on<{ session_id?: string }>('agent-stream:finish', (ev) => {
      const sid = useStore.getState().harnessSessionId;
      if (ev?.session_id && sid && ev.session_id !== sid) return;
      useStore.setState({ pilotChatBusy: false });
    });
    const unsubError = globalEventBus.on<{ session_id?: string }>('agent-stream:error', (ev) => {
      const sid = useStore.getState().harnessSessionId;
      if (ev?.session_id && sid && ev.session_id !== sid) return;
      useStore.setState({ pilotChatBusy: false });
      if (sid) {
        useStore.setState({ harnessSessionId: null });
        window.dispatchEvent(new CustomEvent('haru:task-refresh'));
      }
    });
    return () => {
      unsubPlan();
      unsubPlanApproved();
      unsubPlanRejected();
      unsubDone();
      unsubFinish();
      unsubError();
    };
  }, [stopRun]);

  const approvePlan = useCallback(async () => {
    if (!planPending) return;
    try {
      await harnessApprovePlan(planPending);
    } catch {
      /* best-effort — backend reconciles on next poll */
    }
    setPlanPending(null);
  }, [planPending]);

  function extFromLang(lang: string): string {
    const m: Record<string, string> = {
      js: 'js',
      jsx: 'jsx',
      ts: 'ts',
      tsx: 'tsx',
      python: 'py',
      rust: 'rs',
      go: 'go',
      css: 'css',
      html: 'html',
      json: 'json',
      sql: 'sql',
      yaml: 'yaml',
      yml: 'yaml',
      markdown: 'md',
      bash: 'sh',
      sh: 'sh',
      shell: 'sh',
      powershell: 'ps1',
      cmd: 'bat',
      zsh: 'sh',
    };
    return m[lang.toLowerCase()] || 'txt';
  }

  const handleBackToProjects = useCallback(() => {
    sp(null);
  }, [sp]);

  const openSettings = useCallback(() => setShowSettings(true), []);
  const trustWorkspace = useCallback(async () => {
    const active = useHaruStore.getState().currentProject;
    if (!active) return;
    setTrusting(true);
    try {
      await useHaruStore.getState().setProjectTrusted(active.id, true);
      useStore.getState().addNotification('Workspace trusted', 'success');
    } catch (e) {
      useStore
        .getState()
        .addNotification(`Could not trust workspace: ${e instanceof Error ? e.message : String(e)}`, 'error');
    } finally {
      setTrusting(false);
    }
  }, []);
  const closePanel = useCallback(() => {
    setActivePanel(null);
  }, [setActivePanel]);

  const handleToggleLeftPanel = useCallback(() => {
    if (activePanelRef.current) closePanel();
    else restorePanel();
  }, [closePanel, restorePanel]);
  const closeSettings = useCallback(() => setShowSettings(false), []);
  useEffect(() => {
    const h = () => setShowSettings(false);
    const openTool = (e: Event) => {
      const id = (e as CustomEvent<{ id?: string }>).detail?.id;
      if (id === 'database' || id === 'docker') {
        setShowSettings(false);
        setActivePanel(id);
      }
    };
    window.addEventListener('haru:close-settings', h);
    window.addEventListener('haru:open-tool-view', openTool);
    return () => {
      window.removeEventListener('haru:close-settings', h);
      window.removeEventListener('haru:open-tool-view', openTool);
    };
  }, [setActivePanel]);
  const handleExitConfirmed = useCallback(() => {
    setShowExitDialog(false);
    // destroy() bypasses the close_requested guard (correct after user confirms).
    // Fall back to close() in case destroy is unavailable in the current build.
    getCurrentWindow()
      .destroy()
      .catch(() => {
        void getCurrentWindow().close();
      });
  }, []);

  const panelTitle =
    activePanel === 'files'
      ? 'Files'
      : activePanel === 'git'
        ? 'Git'
        : activePanel === 'insight'
          ? 'Impact & cost'
          : activePanel === 'debug'
            ? 'Run & Debug'
            : activePanel === 'artifacts'
              ? 'Artifacts'
              : activePanel === 'memory'
                ? 'Memory'
                : activePanel === 'database'
                  ? 'Database'
                  : activePanel === 'docker'
                    ? 'Docker'
                    : activePanel === 'agents'
                      ? 'Crew'
                      : activePanel === 'history'
                        ? 'History'
                        : '';

  // Rail-only while the side view is empty: no view is open, or a full view
  // owns the centre. Both bounds equal the rail width, so a persisted wide
  // layout or a drag cannot leave an empty black pane.
  const railOnly = activePanel === null || fullView;
  const toolBounds = toolPanelBounds(activePanel, { railOnly });

  /** One body for the sidebar and full-view stages. Keeping this in one switch
   *  lets both placements and their transitions stay in sync. */
  const renderPanelBody = (item: SidebarItem) => {
    switch (item) {
      case 'files':
        return <MemoFileTreePanel key={fileTreeDir ?? 'none'} />;
      case 'git':
        return (
          <PanelErrorBoundary name="Git">
            <GitPanel />
          </PanelErrorBoundary>
        );
      case 'memory':
        return (
          <PanelErrorBoundary name="Memory">
            <MemoryContent onClose={closePanel} />
          </PanelErrorBoundary>
        );
      case 'database':
        return (
          <PanelErrorBoundary name="Database">
            <Suspense
              fallback={
                <div style={{ padding: 20, color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>
                  Loading database…
                </div>
              }
            >
              <DatabasePanel />
            </Suspense>
          </PanelErrorBoundary>
        );
      case 'docker':
        return (
          <PanelErrorBoundary name="Docker">
            <Suspense
              fallback={
                <div style={{ padding: 20, color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>Loading Docker…</div>
              }
            >
              <DockerPanel />
            </Suspense>
          </PanelErrorBoundary>
        );
      case 'insight':
        return (
          <PanelErrorBoundary name="Insights">
            <InsightsPanel initialTab={insightTab} onClose={closePanel} />
          </PanelErrorBoundary>
        );
      case 'debug':
        return (
          <PanelErrorBoundary name="Debug">
            <DebugPanel />
          </PanelErrorBoundary>
        );
      case 'artifacts':
        return <ArtifactContent />;
      case 'history':
        return (
          <PanelErrorBoundary name="History">
            <HistoryPanel />
          </PanelErrorBoundary>
        );
      default:
        return null;
    }
  };
  if (!p) {
    return (
      <>
        <ThemeSyncMount />
        <ProjectSelector onSelectDirectory={handleSelectDirectory} onOpenSettings={openSettings} />
        <Toasts />
        <AnimatePresence>
          {showSettings && (
            <PanelErrorBoundary name="Settings">
              <SettingsOverlay onClose={closeSettings} />
            </PanelErrorBoundary>
          )}
        </AnimatePresence>
        <AnimatePresence>
          {showOnboarding && <OnboardingOverlay onComplete={() => setShowOnboarding(false)} />}
        </AnimatePresence>
        <AnimatePresence>
          {showExitDialog && (
            <UnsavedWorkDialog onExit={handleExitConfirmed} onCancel={() => setShowExitDialog(false)} />
          )}
        </AnimatePresence>
      </>
    );
  }
  return (
    <>
      <ThemeSyncMount />
      <WorkbenchShell surface="ide" className="haru-workspace" animateIn>
        <TitleBar
          onBackToProjects={handleBackToProjects}
          leftPanelOpen={activePanel !== null}
          onToggleLeftPanel={handleToggleLeftPanel}
        />

        {p.trusted === false && (
          <div className="haru-trust-banner" role="status">
            <span className="haru-trust-icon">
              <PhosphorIcon icon={Shield01Icon} size={15} strokeWidth={1.5} color="currentColor" />
            </span>
            <span className="haru-trust-text">
              <b>Restricted mode.</b> This workspace has not been trusted, so agent requests are disabled.
            </span>
            <button className="haru-trust-action" onClick={() => void trustWorkspace()} disabled={trusting}>
              {trusting ? 'Trusting…' : 'Trust workspace'}
            </button>
          </div>
        )}

        <div className="haru-workspace-row">
          <SplitPane
            id="haru-main-layout"
            orientation="horizontal"
            defaultLayout={mainLayout.defaultLayout}
            onLayoutChanged={(layout) => persistLayout(layout, mainLayout.onLayoutChanged)}
            style={{ flex: 1, minWidth: 0, minHeight: 0 }}
          >
            <SplitPanePanel
              id="tool-panel"
              className={`haru-shell-pane haru-tool-panel${panelAnimating ? ' haru-tool-panel--animating' : ''}`}
              collapsible
              collapsedSize={toolBounds.collapsedSize}
              defaultSize={railOnly ? TOOL_PANEL_RAIL_WIDTH : TOOL_PANEL_DEFAULT_WIDTH}
              minSize={toolBounds.minSize}
              maxSize={toolBounds.maxSize}
              panelRef={toolPanelRef}
              onResize={(size) => {
                // Expanded full view keeps the rail-only dock even at its
                // collapsed width; only a genuinely docked view closes there.
                // Programmatic open must not be mistaken for a user drag.
                if (size.inPixels <= 61 && activePanelRef.current && !fullViewRef.current && !openingPanelRef.current)
                  closePanel();
              }}
              style={{ display: 'flex', flexDirection: 'row', minHeight: 0 }}
            >
              <SidebarFrame
                rail={
                  <PanelErrorBoundary
                    name="Rail"
                    fallbackStyle={{ flex: '0 0 var(--rail-w)', width: 'var(--rail-w)', minWidth: 'var(--rail-w)' }}
                  >
                    <LeftSidebar active={activePanel} onSelect={handleSidebarSelect} onOpenSettings={openSettings} />
                  </PanelErrorBoundary>
                }
                /* Sidebar-only views never expand. Git, Memory, Database and
                   Docker skip this card entirely and render in the full-view
                   stage below. */
                open={activePanel !== null && !fullView}
                ariaLabel={panelTitle ? `${panelTitle} panel` : 'Side panel'}
                contentClassName="haru-side-content"
                headerClassName="haru-side-panel-header"
                header={
                  activePanel === 'files' ? (
                    <PanelActions
                      actions={[
                        {
                          id: 'new-file',
                          label: 'New file',
                          icon: <PhosphorIcon icon={FileAddIcon} size={15} strokeWidth={1.5} color="currentColor" />,
                          onSelect: () => window.dispatchEvent(new CustomEvent('haru:new-file')),
                        },
                        {
                          id: 'new-folder',
                          label: 'New folder',
                          icon: <PhosphorIcon icon={FolderAddIcon} size={15} strokeWidth={1.5} color="currentColor" />,
                          onSelect: () => window.dispatchEvent(new CustomEvent('haru:new-folder')),
                        },
                        {
                          id: 'refresh-tree',
                          label: 'Refresh file tree',
                          icon: <PhosphorIcon icon={RefreshIcon} size={15} strokeWidth={1.5} color="currentColor" />,
                          onSelect: () => window.dispatchEvent(new CustomEvent('haru:refresh-file-tree')),
                        },
                      ]}
                    />
                  ) : null
                }
                beforeBody={activePanel === 'files' ? <ProjectContextSection context={projectContext} /> : null}
                body={
                  activePanel !== null ? (
                    <PanelErrorBoundary name="SidePanel">
                      <div
                        style={{
                          position: 'relative',
                          flex: 1,
                          minHeight: 0,
                          display: 'flex',
                          flexDirection: 'column',
                          overflow: 'hidden',
                        }}
                      >
                        <AnimatePresence mode="wait">
                          <motion.div
                            key={activePanel}
                            initial={{ opacity: 0, x: -10 }}
                            animate={{ opacity: 1, x: 0 }}
                            exit={{ opacity: 0, x: -8 }}
                            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
                            style={{
                              flex: 1,
                              minHeight: 0,
                              display: 'flex',
                              flexDirection: 'column',
                              overflow: 'hidden',
                            }}
                          >
                            {renderPanelBody(activePanel)}
                          </motion.div>
                        </AnimatePresence>
                      </div>
                    </PanelErrorBoundary>
                  ) : null
                }
              />
            </SplitPanePanel>

            <SplitPaneHandle
              id="sep-tool-center"
              // Rail-only means there is nothing to widen: disable the drag.
              // A double click is still an explicit "expand", so it reopens the
              // last view when the side panel is empty.
              disabled={railOnly}
              onDoubleClick={() => {
                if (!activePanelRef.current) restorePanel();
              }}
            />

            <SplitPanePanel
              id="center"
              className="haru-shell-pane haru-center-pane"
              minSize={320}
              style={{ display: 'flex', flexDirection: 'column', minHeight: 0, position: 'relative' }}
            >
              <SplitPane
                id="haru-center-layout"
                orientation="vertical"
                defaultLayout={centerLayout.defaultLayout}
                onLayoutChanged={(layout) => persistLayout(layout, centerLayout.onLayoutChanged)}
                inert={fullView || undefined}
                aria-hidden={fullView || undefined}
                style={{ flex: 1, minWidth: 0, minHeight: 0 }}
              >
                <SplitPanePanel
                  id="editor-stage"
                  collapsible
                  collapsedSize={0}
                  minSize={120}
                  panelRef={editorPanelRef}
                  style={{ display: 'flex', flexDirection: 'column', minHeight: 0 }}
                >
                  <div
                    style={{
                      display: 'flex',
                      flexDirection: 'column',
                      height: '100%',
                      minHeight: 0,
                      position: 'relative',
                    }}
                  >
                    <AnimatePresence>
                      {planPending && (
                        <PlanApprovalBanner
                          onApprove={() => void approvePlan()}
                          onDismiss={() => setPlanPending(null)}
                        />
                      )}
                    </AnimatePresence>
                    <PanelErrorBoundary name="Editor">
                      <SlidePanelViewer />
                    </PanelErrorBoundary>
                  </div>
                </SplitPanePanel>

                <SplitPaneHandle id="sep-editor-terminal" orientation="vertical" />

                <SplitPanePanel
                  id="terminal-panel"
                  className={`haru-terminal-panel${panelAnimating ? ' haru-terminal-panel--animating' : ''}`}
                  collapsible
                  collapsedSize={0}
                  defaultSize={200}
                  // The dock chrome (tab bar + status/actions) is ~90px. The old
                  // 100px floor left roughly one line of terminal body; 136px
                  // keeps a practical body line without crowding short windows.
                  // Collapsed (0) and maximized (resize to total) keep their
                  // existing behavior, and saved larger layouts are untouched.
                  minSize={136}
                  panelRef={terminalPanelRef}
                  onResize={(size) => {
                    if (size.inPixels <= 1 && terminalVisibleRef.current) setTerminalVisible(false);
                  }}
                  style={{ minHeight: 0 }}
                >
                  <PanelErrorBoundary name="Bottom Dock">
                    <motion.div
                      initial={{ opacity: 0, y: 16 }}
                      animate={{ opacity: 1, y: 0 }}
                      transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
                      style={{ height: '100%', minHeight: 0 }}
                    >
                      <BottomDock isActive={terminalVisible} />
                    </motion.div>
                  </PanelErrorBoundary>
                </SplitPanePanel>
              </SplitPane>

              {/* Full-view-only surfaces. Git and Memory always own the centre;
                  the editor/terminal stay mounted underneath so Monaco, scroll
                  positions and the terminal survive the round trip. The view's
                  own header is its only header; Escape or the rail closes it. */}
              <AnimatePresence>
                {fullView && activePanel && (
                  <motion.section
                    key={`full-${activePanel}`}
                    className="haru-expanded-view"
                    data-panel={activePanel}
                    role="region"
                    aria-label={`${panelTitle} full view`}
                    initial={{ opacity: 0, x: -14 }}
                    animate={{ opacity: 1, x: 0 }}
                    exit={{ opacity: 0, x: -10 }}
                    transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
                  >
                    <div className="haru-expanded-body">{renderPanelBody(activePanel)}</div>
                  </motion.section>
                )}
              </AnimatePresence>
            </SplitPanePanel>

            <SplitPaneHandle id="sep-center-chat" />

            <SplitPanePanel
              id="chat-panel"
              className={`haru-shell-pane haru-chat-pane haru-chat-side${panelAnimating ? ' haru-chat-side--animating' : ''}`}
              collapsible
              collapsedSize={0}
              defaultSize={400}
              minSize={380}
              maxSize={760}
              panelRef={chatPanelRef}
              onResize={(size) => {
                if (size.inPixels <= 1 && rightPanelOpenRef.current) setRightPanelOpen(false);
              }}
              style={{ display: 'flex', flexDirection: 'column', minHeight: 0 }}
            >
              {!chatAsOverlay && (
                <PanelErrorBoundary name="Chat">
                  <motion.div
                    initial={{ opacity: 0, x: 28 }}
                    animate={{ opacity: 1, x: 0 }}
                    transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
                    style={{ height: '100%', display: 'flex', flexDirection: 'column', minHeight: 0 }}
                  >
                    <ChatPanel input={input} setInput={setInput} />
                  </motion.div>
                </PanelErrorBoundary>
              )}
            </SplitPanePanel>
          </SplitPane>
        </div>

        <PanelErrorBoundary name="Status Bar">
          <BottomStatus />
        </PanelErrorBoundary>

        {/* Update notice. Dismissible, and only rendered when a check has
            actually found something - `UpdateChecker` publishes into the store
            on a successful configured check. */}
        <PanelErrorBoundary name="Update Banner">
          <UpdateBanner />
        </PanelErrorBoundary>

        {/* Chat as floating dock overlay on narrow windows */}
        <AnimatePresence>
          {chatAsOverlay && rightPanelOpen && (
            <motion.aside
              key="chat-overlay"
              initial={{ opacity: 0, x: 48 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: 48 }}
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
              className="haru-dock"
              style={{
                position: 'fixed',
                top: 'calc(var(--chrome-h) + 8px)',
                right: '8px',
                bottom: 'calc(var(--status-h) + 8px)',
                width: 'min(400px, 92vw)',
                zIndex: 300,
                display: 'flex',
                flexDirection: 'column',
                minHeight: 0,
              }}
            >
              <PanelErrorBoundary name="ChatOverlay">
                <ChatPanel input={input} setInput={setInput} />
              </PanelErrorBoundary>
            </motion.aside>
          )}
        </AnimatePresence>
      </WorkbenchShell>

      <HarnessSessionsBadge />
      <Toasts />

      <AnimatePresence>
        {showSettings && (
          <PanelErrorBoundary name="Settings">
            <SettingsOverlay onClose={closeSettings} />
          </PanelErrorBoundary>
        )}
      </AnimatePresence>

      <AnimatePresence>
        {showOnboarding && <OnboardingOverlay onComplete={() => setShowOnboarding(false)} />}
      </AnimatePresence>

      <AnimatePresence>
        {showExitDialog && <UnsavedWorkDialog onExit={handleExitConfirmed} onCancel={() => setShowExitDialog(false)} />}
      </AnimatePresence>

      {/* Theme picker palette (Ctrl+Alt+Shift+T) */}
      <ThemePicker open={showThemePicker} onClose={() => setShowThemePicker(false)} />

      {/* Unified command palette + quick open (Ctrl+P / Ctrl+Shift+P) */}
      <PanelErrorBoundary name="Command Palette">
        <CommandPalette />
      </PanelErrorBoundary>

      {/* Task picker (dispatched by 'Tasks: Run Task…' when multiple tasks exist) */}
      <TasksPickModal />

      {/* Artifact full-screen preview overlay — renders on top of everything */}
      <ArtifactOverlayPortal />
    </>
  );
}

/* --- File Tree Panel --- */
const TREE_REFRESH_DEBOUNCE_MS = 300;

function joinFsPath(parent: string, name: string): string {
  if (/[\\/]$/.test(parent)) return parent + name;
  return parent + (parent.includes('\\') ? '\\' : '/') + name;
}

function parentOf(path: string): string | null {
  const idx = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  return idx >= 0 ? path.slice(0, idx) : null;
}

function isUnderPath(path: string, root: string): boolean {
  return path === root || path.startsWith(root + '\\') || path.startsWith(root + '/');
}

/** Children of a directory within the loaded tree (null when not found). */
function findChildren(nodes: FileNode[], dirPath: string): FileNode[] | null {
  for (const n of nodes) {
    if (!n.is_dir) continue;
    if (n.absolute_path === dirPath) return n.children ?? [];
    const hit = n.children ? findChildren(n.children, dirPath) : null;
    if (hit) return hit;
  }
  return null;
}

/** Default draft name that doesn't collide with existing siblings ("x 2", "x 3", …). */
function uniqueSiblingName(siblings: FileNode[] | null, base: string): string {
  const taken = new Set((siblings ?? []).map((s) => s.name.toLowerCase()));
  if (!taken.has(base.toLowerCase())) return base;
  const dot = base.lastIndexOf('.');
  const stem = dot > 0 ? base.slice(0, dot) : base;
  const ext = dot > 0 ? base.slice(dot) : '';
  let n = 2;
  while (taken.has(`${stem} ${n}${ext}`.toLowerCase())) n++;
  return `${stem} ${n}${ext}`;
}

function FileTreePanel() {
  const cdir = useStore((s) => s.currentDir);
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const dir = projectPath || cdir;
  const [nodes, setNodes] = useState<FileNode[]>([]);
  const [expandedPaths, setExpandedPaths] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const [selectedPath, setSelectedPath] = useState<string | undefined>();
  const [error, setError] = useState<string | null>(null);
  const seededRef = useRef(false);
  const loadTreeRef = useRef<(expanded: string[]) => void>(() => {});
  const expandedRef = useRef<string[]>([]);
  const refreshTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const nodesRef = useRef<FileNode[]>([]);

  // File-tree mutations
  const addNotification = useStore((s) => s.addNotification);
  const [ctxMenu, setCtxMenu] = useState<FileTreeMenuState | null>(null);
  const [draft, setDraft] = useState<{ parentPath: string | null; isDir: boolean; defaultName: string } | null>(null);
  const [renaming, setRenaming] = useState<{ path: string; name: string } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<FileNode | null>(null);

  const loadTree = useCallback(
    async (expanded: string[]) => {
      if (!dir) return;
      setLoading(true);
      setError(null);
      try {
        const dirKey = dir.replace(/\\/g, '/');
        const dirPrefix = dirKey.endsWith('/') ? dirKey : dirKey + '/';
        const scopedExpanded = expanded
          .map((p) => p.replace(/\\/g, '/'))
          .filter((p) => p === dirKey || p.startsWith(dirPrefix));
        const res = await listDirectory(dir, scopedExpanded);
        const nextNodes = res.nodes || [];
        setNodes(nextNodes);
        // Auto-expand the first level once so the tree shows content immediately.
        if (!seededRef.current) {
          seededRef.current = true;
          const topDirs = nextNodes.filter((n) => n.is_dir).map((n) => n.absolute_path);
          if (topDirs.length > 0) {
            const seed = topDirs.slice(0, 3);
            setExpandedPaths(seed);
            expandedRef.current = seed;
            void loadTree(seed);
          }
        }
      } catch (e) {
        setNodes([]);
        setError((e as Error)?.message || String(e));
      } finally {
        setLoading(false);
      }
    },
    [dir],
  );

  useEffect(() => {
    loadTreeRef.current = loadTree;
  }, [loadTree]);
  useEffect(() => {
    expandedRef.current = expandedPaths;
  }, [expandedPaths]);
  useEffect(() => {
    nodesRef.current = nodes;
  }, [nodes]);

  useEffect(() => {
    seededRef.current = false;
    expandedRef.current = [];
    setExpandedPaths([]);
    setNodes([]);
    setSelectedPath(undefined);
    setError(null);
    void loadTree([]);
  }, [dir, loadTree]);

  // Debounced tree refresh on index / task events — latest-wins coalescing.
  const scheduleTreeRefresh = useCallback(() => {
    if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
    refreshTimerRef.current = setTimeout(() => {
      refreshTimerRef.current = null;
      loadTreeRef.current(expandedRef.current);
    }, TREE_REFRESH_DEBOUNCE_MS);
  }, []);

  useEffect(() => {
    const onTaskRefresh = () => scheduleTreeRefresh();
    window.addEventListener('haru:task-refresh', onTaskRefresh);
    return () => {
      window.removeEventListener('haru:task-refresh', onTaskRefresh);
      if (refreshTimerRef.current) clearTimeout(refreshTimerRef.current);
    };
  }, [scheduleTreeRefresh]);

  const indexVersion = useHaruStore((s) => s.indexVersion);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const prevIndexingStatusRef = useRef<string>(indexingStatus);

  useEffect(() => {
    if (indexVersion === 0) return;
    scheduleTreeRefresh();
  }, [indexVersion, scheduleTreeRefresh]);

  useEffect(() => {
    const prev = prevIndexingStatusRef.current;
    prevIndexingStatusRef.current = indexingStatus;
    if (indexingStatus === 'idle' && prev !== 'idle') scheduleTreeRefresh();
  }, [indexingStatus, scheduleTreeRefresh]);

  const handleToggle = useCallback(
    (path: string) => {
      setExpandedPaths((prev) => {
        const next = prev.includes(path) ? prev.filter((p) => p !== path) : [...prev, path];
        loadTree(next);
        return next;
      });
    },
    [loadTree],
  );

  const handleSelect = useCallback((path: string) => {
    setSelectedPath(path);
    useStore.getState().openFile(path);
  }, []);

  const [outlineOpen, setOutlineOpen] = useState(() => localStorage.getItem('haru-outline-open') === '1');
  const activeTabPath = useStore((s) => s.slidePanelActiveTab);
  const activeTabKind = useStore((s) => s.slidePanelTabs.find((t) => t.path === s.slidePanelActiveTab)?.kind);
  const outlinePath = activeTabKind === 'text' && activeTabPath ? activeTabPath : null;
  const toggleOutline = useCallback(() => {
    setOutlineOpen((v) => {
      const next = !v;
      try {
        localStorage.setItem('haru-outline-open', next ? '1' : '0');
      } catch {
        /* ignore */
      }
      return next;
    });
  }, []);
  const jumpToSymbol = useCallback(
    (line: number, column?: number) => {
      if (!outlinePath) return;
      window.dispatchEvent(
        new CustomEvent('haru:goto-line', {
          detail: { path: outlinePath, line: line + 1, column: (column ?? 0) + 1 },
        }),
      );
    },
    [outlinePath],
  );
  /* The outline's symbol count, for the shared `.haru-badge` in its section
     header. The panel owns the number (only it reads the language server), so
     it reports it up rather than the header reaching into the panel. */
  const [outlineSymbols, setOutlineSymbols] = useState(0);

  const handleTreeContextMenu = useCallback((e: React.MouseEvent, node?: FileNode | null) => {
    e.preventDefault();
    e.stopPropagation();
    setCtxMenu({ x: e.clientX, y: e.clientY, node: node ?? null });
  }, []);

  const startCreate = useCallback(
    (parentDir: string | null, isDir: boolean) => {
      if (!dir) return;
      const siblings = parentDir ? findChildren(nodesRef.current, parentDir) : nodesRef.current;
      setDraft({
        parentPath: parentDir,
        isDir,
        defaultName: uniqueSiblingName(siblings, isDir ? 'New Folder' : 'New File.txt'),
      });
      setSelectedPath(undefined);
      if (parentDir) {
        setExpandedPaths((prev) => {
          if (prev.includes(parentDir)) return prev;
          const next = [...prev, parentDir];
          void loadTree(next);
          return next;
        });
      }
    },
    [dir, loadTree],
  );

  useEffect(() => {
    const onNewFile = () => startCreate(null, false);
    const onNewFolder = () => startCreate(null, true);
    const onRefresh = () => {
      seededRef.current = true;
      void loadTreeRef.current(expandedRef.current);
    };
    window.addEventListener('haru:new-file', onNewFile);
    window.addEventListener('haru:new-folder', onNewFolder);
    window.addEventListener('haru:refresh-file-tree', onRefresh);
    return () => {
      window.removeEventListener('haru:new-file', onNewFile);
      window.removeEventListener('haru:new-folder', onNewFolder);
      window.removeEventListener('haru:refresh-file-tree', onRefresh);
    };
  }, [startCreate]);

  const cancelDraft = useCallback(() => setDraft(null), []);

  const commitDraft = useCallback(
    (name: string) => {
      const d = draft;
      setDraft(null);
      if (!d || !dir) return;
      const target = joinFsPath(d.parentPath ?? dir, name.trim());
      void (async () => {
        try {
          if (d.isDir) await fsCreateDir(target);
          else await fsCreateFile(target, '');
          setSelectedPath(d.isDir ? undefined : target);
          scheduleTreeRefresh();
          if (!d.isDir) void useStore.getState().openFile(target);
        } catch (e) {
          addNotification(
            `Failed to create ${d.isDir ? 'folder' : 'file'}: ${(e as Error)?.message || String(e)}`,
            'error',
          );
        }
      })();
    },
    [draft, dir, scheduleTreeRefresh, addNotification],
  );

  const startRename = useCallback((node: FileNode) => {
    setRenaming({ path: node.absolute_path, name: node.name });
  }, []);

  const cancelRename = useCallback(() => setRenaming(null), []);

  /**
   * One move pipeline for rename and "Move to Folder…": dirty buffers are
   * written to the destination, every affected tab is closed and reopened at
   * its new path, and the tree/selection refresh once. A move is the same
   * operation as a rename with a different parent, so it must not grow a
   * second copy of this bookkeeping.
   */
  const movePathTo = useCallback(
    (oldPath: string, target: string, verb: 'Rename' | 'Move') => {
      const st = useStore.getState();
      const affected = st.slidePanelTabs.filter((t) => isUnderPath(t.path, oldPath)).map((t) => t.path);
      const savedBuffers = new Map<string, string>();
      for (const p of affected) {
        if (st.dirtyFiles.includes(p)) {
          const model = monaco.editor.getModel(monaco.Uri.parse(pathToUri(p)));
          if (model) savedBuffers.set(p, model.getValue());
        }
      }

      void (async () => {
        try {
          await fsRenamePath(oldPath, target);
          useBookmarkStore.getState().moveUnderPath(oldPath, target);
          const s = useStore.getState();
          for (const old of affected) {
            const moved = old === oldPath ? target : target + old.slice(oldPath.length);
            const buffer = savedBuffers.get(old);
            if (buffer !== undefined) {
              try {
                await writeFile(moved, buffer);
              } catch {
                /* keep going - tab stays dirty at the new path */
              }
              disposeMonacoForPath(old);
              s.setFileDirty(old, false);
              s.setFileDirty(moved, true);
            }
            s.closeSlidePanelTab(old);
          }
          for (const old of affected) {
            const moved = old === oldPath ? target : target + old.slice(oldPath.length);
            void s.openFile(moved);
          }
          setSelectedPath((cur) =>
            cur && isUnderPath(cur, oldPath) ? (cur === oldPath ? target : target + cur.slice(oldPath.length)) : cur,
          );
          addNotification(
            `${verb === 'Rename' ? 'Renamed' : 'Moved'} ${oldPath.split(/[\\/]/).pop() || 'item'}`,
            'success',
          );
          scheduleTreeRefresh();
        } catch (e) {
          addNotification(`${verb} failed: ${(e as Error)?.message || String(e)}`, 'error');
        }
      })();
    },
    [scheduleTreeRefresh, addNotification],
  );

  const commitRename = useCallback(
    (oldPath: string, newName: string) => {
      const entry = renaming;
      setRenaming(null);
      if (!entry || entry.path !== oldPath) return;
      const trimmed = newName.trim();
      if (!trimmed || trimmed === entry.name) return;
      const parent = parentOf(oldPath);
      const target = parent ? joinFsPath(parent, trimmed) : trimmed;
      movePathTo(oldPath, target, 'Rename');
    },
    [renaming, movePathTo],
  );

  /** Explorer "Move to Folder…": pick a destination and reuse the rename pipeline. */
  const moveNode = useCallback(
    async (node: FileNode) => {
      try {
        const sel = await open({ directory: true, multiple: false, title: `Move ${node.name} to folder` });
        if (!sel || typeof sel !== 'string') return;
        const dest = sel.replace(/[\\/]+$/, '');
        const currentParent = parentOf(node.absolute_path);
        if (currentParent && dest.toLowerCase() === currentParent.toLowerCase()) return;
        if (node.is_dir && (dest === node.absolute_path || isUnderPath(dest, node.absolute_path))) {
          addNotification('Cannot move a folder inside itself', 'error');
          return;
        }
        movePathTo(node.absolute_path, joinFsPath(dest, node.name), 'Move');
      } catch (e) {
        addNotification(`Move failed: ${(e as Error)?.message || String(e)}`, 'error');
      }
    },
    [movePathTo, addNotification],
  );

  const requestDelete = useCallback((node: FileNode) => setDeleteTarget(node), []);

  const confirmDelete = useCallback(() => {
    const node = deleteTarget;
    setDeleteTarget(null);
    if (!node) return;
    const p = node.absolute_path;
    void (async () => {
      try {
        await fsDeletePath(p, true);
        useBookmarkStore.getState().clearUnderPath(p);
        const s = useStore.getState();
        const victims = s.slidePanelTabs.filter((t) => isUnderPath(t.path, p)).map((t) => t.path);
        for (const vp of victims) {
          disposeMonacoForPath(vp);
          s.setFileDirty(vp, false);
          s.closeSlidePanelTab(vp);
        }
        setSelectedPath((cur) => (cur && isUnderPath(cur, p) ? undefined : cur));
        addNotification(`Deleted ${node.name}`, 'success');
        scheduleTreeRefresh();
      } catch (e) {
        addNotification(`Delete failed: ${(e as Error)?.message || String(e)}`, 'error');
      }
    })();
  }, [deleteTarget, scheduleTreeRefresh, addNotification]);

  if (loading && !nodes.length && !draft)
    return (
      /* Working, not spinning: the dots Loader per guide §5. */
      <div className="haru-side-panel-body" style={{ display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
        <div className="haru-empty">
          <span className="haru-empty-icon">
            <PhosphorIcon icon={Folder01Icon} size={22} strokeWidth={1.5} color="currentColor" />
          </span>
          <Loader variant="dots" size={4} gap={3} style={{ color: 'var(--accent)' }} />
          <span className="haru-empty-hint">Reading the project folder…</span>
        </div>
      </div>
    );
  if (error && !draft)
    return (
      <div className="haru-side-panel-body">
        <div className="haru-empty" role="alert">
          <span className="haru-empty-icon" style={{ color: 'var(--error)' }}>
            <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.5} color="currentColor" />
          </span>
          <span className="haru-empty-sentence" style={{ color: 'var(--error)', wordBreak: 'break-word' }}>
            {error}
          </span>
          <button
            type="button"
            className="haru-row"
            style={{ width: 'fit-content', padding: '2px 12px' }}
            onClick={() => loadTree(expandedPaths)}
          >
            Retry
          </button>
        </div>
      </div>
    );
  if (!nodes.length && !draft)
    return (
      <div className="haru-side-panel-body" style={{ padding: 0 }} onContextMenu={handleTreeContextMenu}>
        <div className="haru-empty">
          <span className="haru-empty-icon">
            <PhosphorIcon icon={Folder01Icon} size={22} strokeWidth={1.5} color="currentColor" />
          </span>
          <span className="haru-empty-sentence">This project folder is empty.</span>
          <span className="haru-empty-hint">Right-click anywhere here for new file and new folder.</span>
        </div>
      </div>
    );

  return (
    <div
      className="haru-side-panel-body"
      style={{ padding: 0, overflow: 'hidden', display: 'flex', flexDirection: 'column' }}
      onContextMenu={handleTreeContextMenu}
    >
      <div style={{ flex: 1, minHeight: 0 }}>
        <FileTree
          nodes={nodes}
          expandedPaths={expandedPaths}
          onToggle={handleToggle}
          onSelect={handleSelect}
          selectedPath={selectedPath}
          onContextMenu={handleTreeContextMenu}
          draftNode={draft}
          onDraftCommit={commitDraft}
          onDraftCancel={cancelDraft}
          renamingPath={renaming?.path}
          onRenameCommit={commitRename}
          onRenameCancel={cancelRename}
        />
      </div>
      {outlinePath && (
        <div style={{ flexShrink: 0, boxShadow: '0 -0.5px 0 var(--border-subtle)' }}>
          <button
            onClick={toggleOutline}
            aria-expanded={outlineOpen}
            className="haru-section"
            style={{ width: '100%' }}
          >
            <span className="haru-section-chevron" data-expanded={outlineOpen}>
              <PhosphorIcon icon={ArrowRight01Icon} size={12} />
            </span>
            <span className="haru-section-title">Outline</span>
            <span className="haru-section-meta">
              {outlineSymbols > 0 && (
                <span className="haru-badge" title={`${outlineSymbols} symbols in this file`}>
                  {outlineSymbols > 999 ? '999+' : outlineSymbols}
                </span>
              )}
            </span>
          </button>
          {outlineOpen && (
            <div style={{ height: 240, overflowY: 'auto', paddingBottom: 4 }}>
              <OutlinePanel path={outlinePath} onJump={jumpToSymbol} onCountChange={setOutlineSymbols} />
            </div>
          )}
        </div>
      )}

      {ctxMenu && !!dir && (
        <FileTreeContextMenu
          position={ctxMenu}
          projectRoot={dir}
          onClose={() => setCtxMenu(null)}
          onNewFile={(dp) => startCreate(dp, false)}
          onNewFolder={(dp) => startCreate(dp, true)}
          onRename={startRename}
          onMove={moveNode}
          onDelete={requestDelete}
        />
      )}
      {deleteTarget && (
        <DeleteConfirmDialog node={deleteTarget} onConfirm={confirmDelete} onCancel={() => setDeleteTarget(null)} />
      )}
    </div>
  );
}

/* --- Memory Panel --- */
function MemoryContent({ onClose }: { onClose?: () => void }) {
  // This instance lives in the wide overlay, so its header control is the
  // restore/minimise action that closes the overlay rather than "open in tab".
  return <MemoryPanel placement="center" onDemote={onClose} />;
}

/* --- Artifact Panel --- */
function ArtifactContent() {
  return (
    <div className="haru-side-panel-body">
      <div className="haru-side-panel-body">
        <div style={sMuted}>Artifact panel removed</div>
      </div>
    </div>
  );
}

/** Orbit console host (view:agents) - GONE, and nothing replaced it.
 *
 *  This used to be the only way a panel reached the workbench centre: two `if`
 *  statements naming `view:agents` and `view:lsp-errors`, mounted as an absolute
 *  overlay over the editor stage and offset by a hard-coded copy of the tab
 *  strip's height (36px) so the tabs stayed clickable. A `view:` tab is an
 *  ordinary entry in `slidePanelTabs`, so the tab strip, the pane layout, the
 *  splits, drag-between-panes and Ctrl+W already worked - but the BODY was
 *  mounted here, outside the pane that owns the tab, which is why a panel never
 *  saw a pane resize and why every additional panel wanted to be a third `if`.
 *
 *  The body is now mounted by the pane that owns the tab:
 *  `SlidePanelViewer` -> `components/viewTabs/ViewTabHost` -> the component
 *  registered for the id in `components/viewTabs/registry.ts`. This file no
 *  longer knows that `agents`, `lsp-errors` or `memory` exist, and a new
 *  full-centre view is a `registerViewTab` call rather than an edit here. */

const MemoFileTreePanel = memo(FileTreePanel);
