import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  FileIcon as File01Icon,
  GitBranchIcon,
  GitDiffIcon as GitCompareIcon,
  GlobeIcon,
  HardDrivesIcon,
  TreeStructureIcon as HierarchyIcon,
  ListIcon as ListViewIcon,
  PaintBrushIcon as PaintBoardIcon,
  PlusIcon as PlusSignIcon,
  TerminalIcon,
  UsersThreeIcon as UserGroupIcon,
} from '@phosphor-icons/react';
import ReviewPanel from '../review/ReviewPanel';
import CheckoutGitPanel from './CheckoutGitPanel';
import BrowserPanel from './BrowserPanel';
import FilePanel from './FilePanel';
import SftpBrowser from '../../components/sftp/SftpBrowser';
import TerminalPanel, { type CommandEntry } from './TerminalPanel';
import RightPanelLauncher from './RightPanelLauncher';
import SupervisorPanel from '../supervision/SupervisorPanel';
import ComponentCanvas from './ComponentCanvas';
import { readPanelMemory, writePanelMemory } from './panelMemory';
import type { RightPanelKind } from './types';
import type { ConversationItem } from '../conversations/useConversations';
import type { ReviewComment } from '../review/types';
import type { GraphNote } from '../../lib/api/graphNotes';

// Cytoscape and the graph stack are heavy and only needed once this tab opens;
// keeping it behind a dynamic import keeps the dock's first paint small.
const GraphPanel = lazy(() => import('./GraphPanel'));
const DockedLogicCanvas = lazy(async () => ({ default: (await import('../../components/chat/LogicCanvas')).DockedLogicCanvas }));

const TAB_META: Record<RightPanelKind, { label: string; icon: typeof ListViewIcon }> = {
  review: { label: 'Review', icon: GitCompareIcon },
  browser: { label: 'Browser', icon: GlobeIcon },
  terminal: { label: 'Terminal', icon: TerminalIcon },
  files: { label: 'Open file', icon: File01Icon },
  graph: { label: 'Graph', icon: HierarchyIcon },
  git: { label: 'Git', icon: GitBranchIcon },
  supervisor: { label: 'Supervisor', icon: UserGroupIcon },
  sftp: { label: 'Server files', icon: HardDrivesIcon },
  canvas: { label: 'Canvas', icon: PaintBoardIcon },
};

export interface RightPanelProps {
  conversation: ConversationItem;
  worktree: string | null;
  commands: CommandEntry[];
  tabs: RightPanelKind[];
  active: RightPanelKind;
  recentlyClosed: RightPanelKind[];
  reviewRequest?: number;
  graphTarget?: { query: string };
  flowTarget?: { source: string };
  onOpenTab: (kind: RightPanelKind) => void;
  onCloseTab: (kind: RightPanelKind) => void;
  onActivateTab: (kind: RightPanelKind) => void;
  onClose: () => void;
  onSendComments: (comments: ReviewComment[]) => void | Promise<void>;
  /** A graph note handed to the thread so the agent answers in context. */
  onSendNote?: (note: GraphNote) => void;
  onOpenInIde: (path: string) => void;
  fallbackFiles?: { path: string; action: string }[];
}

/**
 * RightPanel — the agent window's workspace surface. Tabs are real: several can
 * be open at once, each keeps its own state, and closing the last one collapses
 * the pane instead of leaving an empty frame.
 */
export default function RightPanel({
  conversation,
  worktree,
  commands,
  tabs,
  active,
  recentlyClosed,
  reviewRequest = 0,
  graphTarget,
  flowTarget,
  onOpenTab,
  onCloseTab,
  onActivateTab,
  onClose,
  onSendComments,
  onSendNote,
  onOpenInIde,
  fallbackFiles = [],
}: RightPanelProps) {
  const [launcherOpen, setLauncherOpen] = useState(false);
  const root = worktree ?? conversation.dir;
  // Tab content survives a remount of this view (thread switch, split-pane
  // remount) through the per-checkout memory. The panel chrome itself is
  // persisted in prefs, so the strip does not depend on this component living.
  const remembered = readPanelMemory(root);
  const [fileTarget, setFileTarget] = useState<string | null>(remembered.fileTarget);
  const [fileNonce, setFileNonce] = useState(remembered.fileNonce);
  const [componentTarget, setComponentTarget] = useState<{ id: string; nonce: number } | null>(
    remembered.componentTarget,
  );
  const [canvasMode, setCanvasMode] = useState<'plan' | 'components'>(remembered.canvasMode);

  // The memory is scoped per checkout, so a root change adopts that root's
  // selection instead of writing this one's into it, and only values that
  // belong to the current root are written back.
  const memoryRootRef = useRef(root);
  useEffect(() => {
    if (memoryRootRef.current !== root) {
      memoryRootRef.current = root;
      const next = readPanelMemory(root);
      setFileTarget(next.fileTarget);
      setFileNonce(next.fileNonce);
      setCanvasMode(next.canvasMode);
      setComponentTarget(next.componentTarget);
      return;
    }
    writePanelMemory(root, { fileTarget, fileNonce, canvasMode, componentTarget });
  }, [canvasMode, componentTarget, fileNonce, fileTarget, root]);

  const openTab = useCallback((kind: RightPanelKind) => {
    onOpenTab(kind);
    setLauncherOpen(false);
  }, [onOpenTab]);

  useEffect(() => {
    if (reviewRequest > 0) openTab('review');
  }, [openTab, reviewRequest]);

  useEffect(() => {
    if (graphTarget) openTab('graph');
  }, [graphTarget, openTab]);

  useEffect(() => {
    if (!flowTarget) return;
    setCanvasMode('plan');
    openTab('canvas');
  }, [flowTarget, openTab]);

  const closeTab = useCallback(
    (kind: RightPanelKind) => {
      onCloseTab(kind);
    },
    [onCloseTab],
  );

  const openFile = useCallback(
    (path: string) => {
      setFileTarget(path);
      setFileNonce((n) => n + 1);
      openTab('files');
    },
    [openTab],
  );

  useEffect(() => {
    const onSurface = (event: Event) => {
      const kind = (event as CustomEvent<{ kind?: RightPanelKind }>).detail?.kind;
      if (kind) openTab(kind);
    };
    window.addEventListener('haru:open-surface', onSurface);
    return () => window.removeEventListener('haru:open-surface', onSurface);
  }, [openTab]);

  // A chat "View component" button names a folder under components/. Open the
  // Canvas tab and select it; the sessionStorage handoff covers the case where
  // the dock is still mounting when the button fires.
  useEffect(() => {
    const select = (id: string) => {
      if (!id) return;
      setCanvasMode('components');
      setComponentTarget({ id, nonce: Date.now() });
      openTab('canvas');
    };
    const onOpen = (event: Event) => {
      const id = (event as CustomEvent<{ id?: string }>).detail?.id;
      if (id) select(id);
    };
    window.addEventListener('haru:open-component', onOpen);
    try {
      const pending = sessionStorage.getItem('haru:canvas-target');
      if (pending) {
        sessionStorage.removeItem('haru:canvas-target');
        select(pending);
      }
    } catch {
      /* storage can be unavailable */
    }
    return () => window.removeEventListener('haru:open-component', onOpen);
  }, [openTab]);

  // Closing with Escape is the one shortcut every pane should honour. The
  // thread owns that handler (it also owns the resizer), so this pane only
  // reacts to the launcher being dismissed.
  // Dismiss the launcher when the click lands anywhere else. Escape is handled
  // separately so it can be stopped before the thread closes the whole pane.
  useEffect(() => {
    if (!launcherOpen) return;
    const onDown = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (
        !target?.closest('.haw-right-add') &&
        !target?.closest('.haw-right-launcher-panel') &&
        !target?.closest('.haw-right-launcher')
      ) {
        setLauncherOpen(false);
      }
    };
    document.addEventListener('mousedown', onDown);
    return () => document.removeEventListener('mousedown', onDown);
  }, [launcherOpen]);

  useEffect(() => {
    if (!launcherOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.stopImmediatePropagation();
      setLauncherOpen(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [launcherOpen]);

  // The launcher advertises Ctrl+Alt chords; they have to work while the pane
  // is mounted or the hint is a lie.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && !event.altKey && event.key.toLowerCase() === 't') {
        const last = recentlyClosed[0];
        if (last) {
          event.preventDefault();
          openTab(last);
        }
        return;
      }
      if (!(event.ctrlKey || event.metaKey) || !event.altKey || event.shiftKey) return;
      const kind: RightPanelKind | undefined = (
        { r: 'review', b: 'browser', t: 'terminal', p: 'files', g: 'graph', s: 'git', u: 'supervisor', f: 'sftp', c: 'canvas' } as Record<string, RightPanelKind>
      )[event.key.toLowerCase()];
      if (!kind) return;
      event.preventDefault();
      openTab(kind);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [openTab, recentlyClosed]);

  // A tablist is one tab stop with arrow-key movement inside it; every tab
  // being tabbable made the dock a long Tab gauntlet and ignored the ARIA
  // tabs pattern.
  const onTabListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (tabs.length === 0) return;
    const index = Math.max(0, tabs.indexOf(active));
    let next: RightPanelKind | null = null;
    if (event.key === 'ArrowRight') next = tabs[(index + 1) % tabs.length];
    else if (event.key === 'ArrowLeft') next = tabs[(index - 1 + tabs.length) % tabs.length];
    else if (event.key === 'Home') next = tabs[0];
    else if (event.key === 'End') next = tabs[tabs.length - 1];
    if (!next) return;
    event.preventDefault();
    onActivateTab(next);
    window.setTimeout(() => document.getElementById(`haw-tab-${next}`)?.focus(), 0);
  };

  // Every open tab stays mounted and inactive ones are hidden, not unmounted:
  // a browser keeps its page, the file panel keeps its scroll and search, and
  // Canvas keeps its selection. Rebuilding the element map on every render is
  // harmless because React reconciles by key.
  const bodies = useMemo(() => tabs.map((kind) => {
    switch (kind) {
      case 'browser':
        return { kind, node: <BrowserPanel /> };
      case 'terminal':
        return { kind, node: <TerminalPanel entries={commands} root={root} /> };
      case 'git':
        return { kind, node: <CheckoutGitPanel key={root} root={root} /> };
      case 'supervisor':
        return { kind, node: <SupervisorPanel projectDir={conversation.dir} /> };
      case 'sftp':
        // SSH profiles are keyed by the canonical project root, never by the
        // per-thread worktree checkout. FilePanel below stays worktree-scoped.
        return { kind, node: <SftpBrowser variant="panel" projectDir={conversation.dir} /> };
      case 'canvas':
        return {
          kind,
          node: (
            <div className="haw-vanta-view">
              {flowTarget && <div className="haw-artifact-toolbar" role="group" aria-label="Canvas view">
                <button className="haw-mini-btn" type="button" aria-pressed={canvasMode === 'plan'} onClick={() => setCanvasMode('plan')}>Plan</button>
                <button className="haw-mini-btn" type="button" aria-pressed={canvasMode === 'components'} onClick={() => setCanvasMode('components')}>Components</button>
              </div>}
              {flowTarget && canvasMode === 'plan' ? (
                <Suspense fallback={<p role="status">Loading plan…</p>}>
                  <DockedLogicCanvas source={flowTarget.source} threadId={conversation.threadId} />
                </Suspense>
              ) : <ComponentCanvas root={root} targetId={componentTarget?.id ?? null} targetNonce={componentTarget?.nonce} />}
            </div>
          ),
        };
      case 'graph':
        return {
          kind,
          node: (
            <Suspense fallback={<div className="haw-right-muted">Loading graph…</div>}>
              <GraphPanel
                dir={conversation.dir}
                searchTarget={graphTarget}
                onAskAgent={onSendNote}
                onOpenFile={(path) => onOpenInIde(path)}
              />
            </Suspense>
          ),
        };
      case 'files':
        return {
          kind,
          node: (
            <FilePanel
              root={root}
              projectPath={conversation.dir}
              initialPath={fileTarget}
              targetKey={fileNonce}
              onOpenInIde={onOpenInIde}
            />
          ),
        };
      case 'review':
      default:
        return {
          kind,
          node: (
            <ReviewPanel
              conversation={conversation}
              worktree={worktree}
              onClose={onClose}
              onSendComments={onSendComments}
              onOpenFile={openFile}
              fallbackFiles={fallbackFiles}
              embedded
            />
          ),
        };
    }
  }), [canvasMode, commands, componentTarget, conversation, fallbackFiles, fileNonce, fileTarget, flowTarget, graphTarget, onClose, onOpenInIde, onSendComments, onSendNote, openFile, root, tabs, worktree]);

  return (
    <section className="haw-right" id="haw-workspace-side-panel" aria-label="Workspace panel">
      <div className="haw-right-tabs" role="tablist" aria-label="Workspace tabs" onKeyDown={onTabListKeyDown}>
        {tabs.map((kind) => {
          const meta = TAB_META[kind];
          const isActive = kind === active;
          return (
            <div key={kind} className={`haw-right-tab${isActive ? ' haw-active' : ''}`}>
              <button
                type="button"
                role="tab"
                id={`haw-tab-${kind}`}
                aria-controls="haw-right-body"
                aria-selected={isActive}
                tabIndex={isActive ? 0 : -1}
                className="haw-right-tab-main"
                onClick={() => {
                  onActivateTab(kind);
                  setLauncherOpen(false);
                }}
              >
                <PhosphorIcon
                  icon={meta.icon}
                  size={15}
                  strokeWidth={1.7}
                  color="currentColor"
                  filled={isActive}
                />
                <span>{meta.label}</span>
              </button>
              <button
                type="button"
                className="haw-right-tab-close"
                aria-label={`Close ${meta.label}`}
                title={`Close ${meta.label}`}
                onClick={() => closeTab(kind)}
              >
                <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={2} color="currentColor" />
              </button>
            </div>
          );
        })}

        {tabs.length < 6 && (
          <div className="haw-right-add">
            <button
              type="button"
              className={`haw-icon-btn${launcherOpen ? ' haw-active' : ''}`}
              title="New tab"
              aria-expanded={launcherOpen}
              aria-controls="haw-right-body"
              onClick={() => setLauncherOpen((v) => !v)}
            >
              <PhosphorIcon
                icon={PlusSignIcon}
                size={16}
                strokeWidth={1.9}
                color="currentColor"
                filled={launcherOpen}
              />
            </button>
          </div>
        )}
      </div>

      <div
        className="haw-right-body"
        id="haw-right-body"
        role="tabpanel"
        aria-labelledby={`haw-tab-${active}`}
      >
        {launcherOpen && (
          <RightPanelLauncher
            onOpen={openTab}
            recent={recentlyClosed}
            onClose={() => setLauncherOpen(false)}
          />
        )}
        {bodies.map(({ kind, node }) => (
          <div
            key={kind}
            className="haw-right-tab-body"
            data-surface={kind}
            hidden={launcherOpen || kind !== active}
          >
            {node}
          </div>
        ))}
      </div>
    </section>
  );
}
