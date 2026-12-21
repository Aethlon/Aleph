import { Component, lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { PhosphorIcon } from '../components/PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import Rail from './rail/Rail';
import Canvas from './canvas/Canvas';
import { HistoryWindowHost } from './history/HistoryWindow';
import { ToolApprovalQueue } from '../packages/agent-ui/approval/ToolApproval';
import { useConversations } from './conversations/useConversations';
import { useAgentWindowStore } from './agentStore';
import { useAgentPrefs } from './prefs';
import {
  RAIL_PAGE_ID,
  RAIL_TOGGLE_ID,
  closeRailPage,
  consumeRailPageRestoreFocus,
  setRailPageOpen,
  useNarrowRail,
  useRailPageOpen,
} from './layout';
import { useCompletionAlerts } from './useCompletionAlerts';
import { useEvoNotifications } from './evo/useEvoNotifications';
import FirstRunOnboarding from './onboarding/FirstRunOnboarding';
import { useFirstRunProviderGate } from './onboarding/useFirstRunProviderGate';
import { useAlephUser } from '../auth/authUser';
import { COMPOSER_SEED_EVENT, XW_EVENTS, listenXw, markAgentWindowReady, replyAgentWindowReady, takePendingOpenBotThread } from '../lib/windowAgent';
import type { ModelChangedPayload, NewConversationPayload, OpenBotThreadPayload, OpenInChatPayload } from '../lib/windowAgent';
import { registerComposerAction } from '../components/composer/useSlashActions';
import { listMcpTools } from '../lib/api/mcp';
import { harnessAbort } from '../lib/api/harness';
import { getActiveSurface } from '../lib/surface';

const SettingsOverlay = lazy(() => import('../components/SettingsOverlay'));

/**
 * AgentWorkspace - the standalone agentic window body.
 * Layout: [LEFT RAIL | CANVAS flex-1]. The rail is authored at 340px and
 * clipped by `.haw-rail-shell` to 312px (276px <=1120px, 248px <=960px). Below
 * 720px the rail becomes a full-screen page opened from the chrome toggle:
 * closed it is hidden (inert, aria-hidden), open it covers the workspace and
 * the conversation header offers the way back.
 *
 * Also owns:
 * - cross-window event wiring (newConversation / modelChanged / sessionStarted)
 * - the in-window 'haru-agent-new-conversation' DOM CustomEvent
 * - MCP tool ? composer slash-action registration (best-effort)
 * - global keyboard: Alt+?/? conversation stepping, Esc closes overlays/dock
 */

/** React 19 unmounts the whole root on an uncaught render error. In this window
 *  that takes the menubar and the rail with it, so a single bad payload from one
 *  canvas leaves a blank window with no way back. */
class CanvasBoundary extends Component<{ children: ReactNode }, { error: string | null }> {
  state = { error: null as string | null };
  static getDerivedStateFromError(e: Error) {
    return { error: e.message };
  }
  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="haw-canvas-failure">
        <span className="haw-canvas-failure-title">This view failed to render</span>
        <span className="haw-canvas-failure-detail">{this.state.error}</span>
        <button
          type="button"
          className="haw-mini-btn"
          onClick={() => this.setState({ error: null })}
        >
          <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} color="currentColor" />
          Reload view
        </button>
      </div>
    );
  }
}

/** Register each connected MCP tool as a `/tool` slash action. Best-effort. */
async function registerMcpComposerActions(): Promise<void> {
  try {
    const tools = await listMcpTools();
    for (const tool of tools) {
      registerComposerAction({
        id: `mcp:${tool.server}:${tool.name}`,
        title: tool.name,
        description: tool.description || `MCP tool from ${tool.server}`,
        source: 'mcp',
        run: ({ input, setInput }) => {
          setInput(`${input}${input.endsWith(' ') || input === '' ? '' : ' '}/mcp:${tool.name} `);
        },
      });
    }
  } catch (e) {
    console.debug('[haru-agent] mcp tool registration skipped', e);
  }
}

export interface AgentWorkspaceProps {
  /** Reserved; unknown props must not crash the workspace. */
  [key: string]: unknown;
}

export default function AgentWorkspace(_props: AgentWorkspaceProps = {}) {
  const narrow = useNarrowRail();
  const railPageOpen = useRailPageOpen();
  const railCollapsedPref = useAgentPrefs((s) => s.railCollapsed);
  // Below the breakpoint the rail is a full-screen page, not a column: closed
  // means hidden, open means it covers the whole workspace. On desktop the
  // work-area top-left toggle collapses the rail column.
  const railPageVisible = narrow && railPageOpen;
  const collapsed = narrow ? !railPageVisible : railCollapsedPref;
  const railPageRef = useRef<HTMLDivElement>(null);
  // Desktop-only hover peek: reaching the left edge slides the collapsed rail
  // in over the canvas without resizing it. Moving away (or picking a view)
  // plays the slide-out before the overlay is removed.
  const [peekPhase, setPeekPhase] = useState<'closed' | 'open' | 'closing'>('closed');
  const peeking = !narrow && collapsed && peekPhase === 'open';
  const peekClosing = !narrow && collapsed && peekPhase === 'closing';
  const openPeek = useCallback(() => setPeekPhase('open'), []);
  const closePeek = useCallback(
    () => setPeekPhase((phase) => (phase === 'open' ? 'closing' : phase)),
    [],
  );
  const PEEK_EDGE_PX = 8;
  const PEEK_CLOSE_PX = 280;
  const PEEK_CLOSE_MS = 220;

  const { groups, flat, loading } = useConversations();
  useCompletionAlerts();
  useEvoNotifications();

  const view = useAgentWindowStore((s) => s.view);
  const openConversationId = useAgentWindowStore((s) => s.openConversationId);
  const settingsOpen = useAgentWindowStore((s) => s.settingsOpen);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);
  const historyOpen = useAgentWindowStore((s) => s.historyOpen);
  const setHistoryOpen = useAgentWindowStore((s) => s.setHistoryOpen);
  const setDockOpen = useAgentWindowStore((s) => s.setDockOpen);
  const focusComposerTick = useAgentWindowStore((s) => s.composerFocusTick);
  const showSyncNote = useAgentWindowStore((s) => s.showSyncNote);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const firstRun = useFirstRunProviderGate();
  const authUser = useAlephUser();
  /**
   * Auth is the outer gate (AlephAuthGate unmounts this workspace until a
   * verified account exists). Onboarding is the next gate: once authenticated,
   * a first-run profile must complete or skip onboarding before the canvas is
   * usable, regardless of which view was selected.
   */
  const firstRunActive = Boolean(authUser) && firstRun.phase !== 'hidden' && !loading;

  // -- Narrow rail page -----------------------------------------------------
  // Widening the window hands the rail back to the desktop layout.
  useEffect(() => {
    if (!narrow) closeRailPage();
  }, [narrow]);

  useEffect(() => {
    if (narrow || !collapsed) setPeekPhase('closed');
  }, [narrow, collapsed]);

  // Picking anything in the peeked rail dismisses it with the slide-out.
  useEffect(() => {
    closePeek();
  }, [view, openConversationId, closePeek]);

  useEffect(() => {
    if (peekPhase !== 'closing') return;
    const timer = window.setTimeout(() => setPeekPhase('closed'), PEEK_CLOSE_MS);
    return () => window.clearTimeout(timer);
  }, [peekPhase]);

  useEffect(() => {
    if (!peeking) return;
    const railEl = railPageRef.current?.querySelector<HTMLElement>('.haw-rail');
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') closePeek();
    };
    const onPointerMove = (event: PointerEvent) => {
      if (event.pointerType === 'touch') return;
      const rect = railEl?.getBoundingClientRect();
      const right = rect && rect.width > 0 ? rect.right : PEEK_CLOSE_PX;
      const outsideY = rect && rect.height > 0 &&
        (event.clientY < rect.top || event.clientY > rect.bottom);
      // Peek is a hover state: once the cursor leaves the sidebar overlay
      // (or moves onto the canvas) it closes immediately.
      if (event.clientX > right || outsideY) closePeek();
    };
    const onRailLeave = () => closePeek();
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('pointermove', onPointerMove);
    railEl?.addEventListener('pointerleave', onRailLeave);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('pointermove', onPointerMove);
      railEl?.removeEventListener('pointerleave', onRailLeave);
    };
  }, [peeking, closePeek]);

  // Settings is a full page of its own; it wins over the session page.
  useEffect(() => {
    if (settingsOpen) closeRailPage();
  }, [settingsOpen]);

  // Focus moves into the page when it opens, and back to the sidebar toggle
  // when it closes. Toggle/Esc mark the close as focus-restoring; a close
  // caused by navigation does not.
  const railPageWasVisible = useRef(false);
  useEffect(() => {
    const wasVisible = railPageWasVisible.current;
    railPageWasVisible.current = railPageVisible;
    if (railPageVisible === wasVisible) return;
    if (railPageVisible) {
      const target = railPageRef.current?.querySelector<HTMLElement>('[data-rail-autofocus]');
      (target ?? railPageRef.current)?.focus();
      return;
    }
    consumeRailPageRestoreFocus();
    document.getElementById(RAIL_TOGGLE_ID)?.focus();
  }, [railPageVisible]);

  // A thread selected anywhere (rail, history, cross-window event) leaves the
  // page. Remember what was selected when it opened so the existing selection
  // does not close it immediately.
  const railPageSelection = useRef<{ threadId: string | null } | null>(null);
  useEffect(() => {
    if (!railPageVisible) {
      railPageSelection.current = null;
      return;
    }
    if (!railPageSelection.current) {
      railPageSelection.current = { threadId: openConversationId };
      return;
    }
    if (openConversationId !== railPageSelection.current.threadId) closeRailPage();
  }, [railPageVisible, openConversationId]);

  // Streaming = the currently-viewed session is still queued/running.
  const activeConv = useMemo(
    () => flat.find((f) => f.threadId === openConversationId) ?? null,
    [flat, openConversationId],
  );
  const streaming =
    view === 'conversation' &&
    Boolean(
      activeConv &&
      !activeConv.pending &&
      (activeConv.status === 'queued' || activeConv.status === 'running'),
    );

  const handleStop = useCallback(() => {
    const active = useAgentWindowStore.getState();
    const id = active.openConversationId;
    if (!id || id.startsWith('pending-')) return;
    const conv = flat.find((c) => c.threadId === id);
    if (!conv) {
      showSyncNote('Could not abort: this thread is not loaded yet.');
      return;
    }
    // A thread can own several sessions; the live one may not be the latest.
    const ids = [...new Set([conv.sessionId, ...conv.sessionIds])].filter(Boolean);
    void Promise.allSettled(ids.map((sessionId) => harnessAbort(sessionId))).then((results) => {
      const failed = results.filter((result) => result.status === 'rejected');
      if (failed.length === ids.length) {
        const reason = failed[0]?.status === 'rejected' ? String(failed[0].reason) : 'unknown error';
        showSyncNote(`Could not abort this run: ${reason}`);
      }
    });
  }, [flat, showSyncNote]);

  // -- Cross-window + in-window events -------------------------------------
  const onDomNewConversation = useCallback(() => {
    closeRailPage();
    const state = useAgentWindowStore.getState();
    state.setComposeOpen(true);
    state.focusComposer();
    // Ctrl+N / File -> New conversation from a thread has to leave the thread,
    // not just focus the follow-up composer.
    if (state.view !== 'home') state.setView('home');
  }, []);

  useEffect(() => {
    const onNewInProject = () => {
      closeRailPage();
      const state = useAgentWindowStore.getState();
      if (state.view !== 'home') state.setView('home');
      state.setComposeOpen(true);
      state.focusComposer();
    };
    window.addEventListener('haru:new-chat-in-project', onNewInProject);
    return () => window.removeEventListener('haru:new-chat-in-project', onNewInProject);
  }, []);

  const seedComposer = useCallback((payload?: OpenInChatPayload) => {
    if (payload) useAgentWindowStore.getState().seedComposer(payload.text);
  }, []);

  useEffect(() => {
    const unlisteners: Array<() => void> = [];
    let disposed = false;

    // Readiness is announced only after the listener registrations have
    // actually resolved: the main window holds cross-window sends until this
    // fires, so announcing earlier would let a `newConversation` slip through
    // into a window with nothing listening yet.
    void Promise.allSettled([
      listenXw<NewConversationPayload>(XW_EVENTS.newConversation, () => {
        if (!disposed) onDomNewConversation();
      }),
      listenXw<ModelChangedPayload>(XW_EVENTS.modelChanged, ({ payload }) => {
        if (disposed) return;
        const label = payload?.modelId ?? payload?.provider ?? '';
        useAgentPrefs.getState().setLastModelEcho(label || null);
        if (label) showSyncNote(`Model synced: ${label}`);
      }),
      listenXw<OpenInChatPayload>(XW_EVENTS.openInChat, ({ payload }) => {
        if (!disposed) seedComposer(payload);
      }),
      listenXw<OpenBotThreadPayload>(XW_EVENTS.openBotThread, ({ payload }) => {
        if (!disposed && payload?.threadId) openConversation(payload.threadId, payload.dir);
      }),
      listenXw(XW_EVENTS.agentReadyRequest, () => {
        if (!disposed) replyAgentWindowReady();
      }),
    ]).then((results) => {
      let ready = !disposed;
      for (const result of results) {
        if (result.status === 'rejected') {
          ready = false;
          if (!disposed) console.warn('[haru-agent] Could not register a window listener', result.reason);
        } else if (disposed) {
          result.value();
        } else {
          unlisteners.push(result.value);
        }
      }
      if (ready) markAgentWindowReady();
    });

    // In-window DOM dispatch (Chrome menu + Ctrl+N path).
    window.addEventListener(XW_EVENTS.newConversation, onDomNewConversation);
    const onSeed = (event: Event) => seedComposer((event as CustomEvent<OpenInChatPayload>).detail);
    window.addEventListener(COMPOSER_SEED_EVENT, onSeed);

    return () => {
      disposed = true;
      for (const un of unlisteners) un();
      window.removeEventListener(XW_EVENTS.newConversation, onDomNewConversation);
      window.removeEventListener(COMPOSER_SEED_EVENT, onSeed);
    };
  }, [showSyncNote, onDomNewConversation, seedComposer, openConversation]);

  // A bot thread handed off before this webview existed (IDE "Open in ADE").
  useEffect(() => {
    const pending = takePendingOpenBotThread();
    if (pending) openConversation(pending.threadId, pending.dir);
  }, [openConversation]);

  // -- MCP slash actions ----------------------------------------------------
  useEffect(() => {
    void registerMcpComposerActions();
  }, []);

  // -- Keyboard: Alt+?/? step conversations; Esc closes overlays/dock ------
  const stepSelection = useCallback((delta: number) => {
    if (flat.length === 0) return;
    const idx = flat.findIndex((f) => f.threadId === openConversationId);
    const next = Math.min(flat.length - 1, Math.max(0, (idx === -1 ? 0 : idx) + delta));
    openConversation(flat[next].threadId, flat[next].dir);
  }, [flat, openConversationId, openConversation]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'agent') return;
      const target = e.target as HTMLElement | null;
      const inTextField =
        !!target &&
        (target.tagName === 'TEXTAREA' ||
          target.tagName === 'INPUT' ||
          target.isContentEditable);

      if (e.key === 'Escape') {
        // The full-screen session page is the topmost surface on a narrow
        // layout; Esc closes it and hands focus back to the chrome toggle.
        if (railPageVisible) {
          setRailPageOpen(false, { restoreFocus: true });
          e.preventDefault();
          return;
        }
        if (useAgentWindowStore.getState().settingsOpen) {
          setSettingsOpen(false);
          e.preventDefault();
          return;
        }
        if (useAgentWindowStore.getState().historyOpen) {
          setHistoryOpen(false);
          e.preventDefault();
          return;
        }
        if (!inTextField && useAgentWindowStore.getState().dockOpen) {
          setDockOpen(false);
          e.preventDefault();
        }
        return;
      }

      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'k') {
        // A focused view may own Ctrl+K (the Vanta graph search handles it in
        // the capture phase). Only fall back to session history when nobody
        // else claimed the chord.
        if (e.defaultPrevented) return;
        e.preventDefault();
        useAgentWindowStore.getState().setHistoryOpen(true);
        return;
      }

      if (e.altKey && !inTextField) {
        if (e.key === 'ArrowDown') { e.preventDefault(); stepSelection(1); }
        else if (e.key === 'ArrowUp') { e.preventDefault(); stepSelection(-1); }
        // Alt+Left/Right step the view history. The nav cluster's arrows have
        // driven this stack since it existed but had no keyboard equivalent,
        // so the only way back was reaching for the mouse.
        else if (e.key === 'ArrowLeft') {
          const st = useAgentWindowStore.getState();
          if (st.canGoBack()) { e.preventDefault(); st.goBack(); }
        } else if (e.key === 'ArrowRight') {
          const st = useAgentWindowStore.getState();
          if (st.canGoForward()) { e.preventDefault(); st.goForward(); }
        }
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [railPageVisible, setSettingsOpen, setDockOpen, setHistoryOpen, stepSelection]);

  return (
    <div
      className={`haw-workspace${settingsOpen ? ' is-settings-open' : ''}${narrow ? ' is-narrow' : ''}${railPageVisible ? ' is-rail-page-open' : ''}`}
      onPointerMove={(event) => {
        if (narrow || !collapsed || event.pointerType === 'touch') return;
        if (event.clientX <= PEEK_EDGE_PX) openPeek();
      }}
    >
      <div
        id={RAIL_PAGE_ID}
        ref={railPageRef}
        className={`haw-rail-shell${collapsed ? ' is-collapsed' : ''}${peeking ? ' is-peeking' : ''}${peekClosing ? ' is-peeking-closing' : ''}`}
        tabIndex={railPageVisible ? -1 : undefined}
        aria-hidden={(collapsed && !peeking) || undefined}
        inert={(collapsed && !peeking) || undefined}
        onPointerLeave={() => {
          if (peeking) closePeek();
        }}
      >
        {/* Narrow interpretation: the rail session list belongs to the
            dashboard/home screens. With a conversation open the narrow rail
            page shows the workspace nav (and floating actions) without the
            session list; desktop always shows it. */}
        <Rail
          groups={groups}
          flat={flat}
          loading={loading}
          showSessionList={!narrow || view === 'home' || view === 'dashboard' || view === 'bots'}
        />
      </div>
      {/* No back button on narrow: the floating sidebar toggle (Chrome)
          owns the top-left corner and opens/closes the rail page, so the
          conversation header needs no second affordance in the same spot. */}
      <CanvasBoundary>
        {settingsOpen ? (
          <Suspense fallback={<div className="haru-agent-boot haru-agent-boot-label" role="status">Opening settings</div>}>
            <SettingsOverlay embedded onClose={() => setSettingsOpen(false)} />
          </Suspense>
        ) : firstRunActive ? (
          <FirstRunOnboarding
            providers={firstRun.providers}
            loading={firstRun.loading}
            loadFailed={firstRun.loadFailed}
            onConnected={() => void firstRun.refresh()}
            onRetry={() => void firstRun.refresh()}
            onSkip={firstRun.skip}
            onContinue={firstRun.complete}
            onOpenSettings={firstRun.openProviderSettings}
            sharing={firstRun.sharing}
            onSharingChange={firstRun.setSharing}
            initialStep={firstRun.initialStep}
          />
        ) : (
          <Canvas
            conversations={flat}
            streaming={streaming}
            onStop={handleStop}
            focusTick={focusComposerTick}
            loading={loading}
          />
        )}
      </CanvasBoundary>

      {/* A pending approval blocks the run wherever the person happens to be.
          Rendering the queue in the canvas meant a session started from the hub
          timed out its tool calls with nothing on screen to answer. */}
      <div className="haw-approval-dock">
        <ToolApprovalQueue />
      </div>

      <HistoryWindowHost
        open={historyOpen}
        groups={groups}
        flat={flat}
        onClose={() => setHistoryOpen(false)}
      />
    </div>
  );
}
