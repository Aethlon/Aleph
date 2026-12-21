import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import HomeView from './HomeView';
import HomeBackdrop from './HomeBackdrop';
import DashboardView from '../dashboard/DashboardView';
import SplitPanes from './SplitPanes';
import SplitPicker from './SplitPicker';
import ConversationLayout from './ConversationLayout';
import { restoreSplitView, useAgentWindowStore, type AgentView } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import { useHaruStore } from '../../store/haruStore';
import type { ConversationItem } from '../conversations/useConversations';
import { harnessAbort } from '../../lib/api/harness';
import { preloadThreadProjection, readThreadCache, threadProjectionScope } from './threadCache';

const ConversationView = lazy(() => import('./ConversationView'));
import CrewChatView from './CrewChatView';
const InboxView = lazy(() => import('../inbox/InboxView'));
const VantaView = lazy(() => import('../right/VantaView'));
const ScmView = lazy(() => import('../scm/ScmView'));
const ArtifactWorkspace = lazy(() => import('../../packages/aleph-artifacts/ArtifactWorkspace'));
import RoomsWorkspace from '../../packages/aleph-crew-room/RoomsWorkspace';
const BotsWorkspace = lazy(() => import('../bots/BotsWorkspace'));
const CloudAgentView = lazy(() => import('../cloud/CloudAgentView'));

/**
 * Canvas - swaps the main content area between home / history /
 * tasks / conversation with a =180ms crossfade (easeSnappy).
 * 'history' reuses the home composer (the rail already lists the history).
 *
 * In the conversation view the canvas can host two panes side by side: the
 * primary thread stays `openConversationId`, the secondary one is resolved
 * from `split.secondaryConversationId`. SplitPanes keeps the primary mounted
 * across the toggle, so entering or leaving split does not restart the thread
 * the person is reading.
 */

const EASE_SNAPPY: [number, number, number, number] = [0.16, 1, 0.3, 1];
// Home overview <-> new-session composer: fade the foreground content away
// before the next surface fades in, leaving the shared background in place.
// Kept in sync with canvas-home.css.
const HOME_FADE_OUT_MS = 260;
const HOME_FADE_IN_MS = 520;
const isHomeSurface = (view: AgentView) =>
  view === 'dashboard' || view === 'home' || view === 'history';

function CanvasLoading({ label }: { label: string }) {
  return (
    <div className="haw-canvas-loading" role="status" aria-label={label}>
      <div className="haw-canvas-loading-head" />
      <div className="haw-canvas-loading-row" />
      <div className="haw-canvas-loading-row" />
      <div className="haw-canvas-loading-row" />
      <span className="haw-canvas-loading-label">{label}</span>
    </div>
  );
}

/** A conversation is live when its latest session is queued or running. */
function isLiveConversation(conversation: ConversationItem | null): boolean {
  return Boolean(
    conversation &&
    !conversation.pending &&
    (conversation.status === 'queued' || conversation.status === 'running'),
  );
}

export interface CanvasProps {
  conversations: ConversationItem[];
  streaming: boolean;
  onStop: () => void;
  focusTick: number;
  loading: boolean;
}

export default function Canvas({ conversations, streaming, onStop, focusTick, loading }: CanvasProps) {
  const view = useAgentWindowStore((s) => s.view);
  const reduceMotion = useReducedMotion();
  // `view` is the store's target; `renderedView` may lag behind during the
  // fade-out half of a Home <-> New session swap so the old content can leave
  // before the new content mounts.
  const [renderedView, setRenderedView] = useState(view);
  const [contentPhase, setContentPhase] = useState<'idle' | 'out' | 'in'>('idle');
  const renderedViewRef = useRef(view);
  const pendingViewRef = useRef<AgentView | null>(null);
  const [automationThread] = useState<string | null>(null);
  const openConversationId = useAgentWindowStore((s) => s.openConversationId);
  const crewBotId = useAgentWindowStore((s) => s.crewBotId);
  const openRoomId = useAgentWindowStore((s) => s.openRoomId);
  const setOpenRoomId = useAgentWindowStore((s) => s.setOpenRoomId);
  const closeConversation = useAgentWindowStore((s) => s.closeConversation);
  const split = useAgentWindowStore((s) => s.split);
  const [workspaceHost, setWorkspaceHost] = useState<HTMLDivElement | null>(null);
  const closeSplit = useAgentWindowStore((s) => s.closeSplit);
  const toggleSplit = useAgentWindowStore((s) => s.toggleSplit);
  const setSplitConversation = useAgentWindowStore((s) => s.setSplitConversation);
  const setSplitRatio = useAgentWindowStore((s) => s.setSplitRatio);
  const focusSplitPane = useAgentWindowStore((s) => s.focusSplitPane);
  const currentProjectPath = useHaruStore((s) => s.currentProject?.path ?? null);
  const projects = useHaruStore((s) => s.projects);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);

  const active = useMemo(
    () => conversations.find((c) => c.threadId === openConversationId) ?? null,
    [conversations, openConversationId],
  );
  const secondary = useMemo(
    () =>
      split.secondaryConversationId
        ? conversations.find((c) => c.threadId === split.secondaryConversationId) ?? null
        : null,
    [conversations, split.secondaryConversationId],
  );

  const dir = active?.dir;
  const threadId = active?.threadId;
  const sessionId = active?.sessionId;
  const sessionKey = active?.sessionIds.join('|') ?? '';
  const pending = active?.pending;
  const running = active?.running ?? false;
  // The Artifact workspace is scoped to the active conversation's checkout
  // first, then the project the window is on, then the last project opened
  // here. It still works with no project (the registry then lists all
  // artifacts), so the directory stays nullable.
  const artifactDir = dir ?? currentProjectPath ?? lastProjectPath ?? null;
  // Rooms work with or without a project; the workspace hint follows the same
  // fallback order as the Artifact workspace.
  const roomsDir = dir ?? currentProjectPath ?? lastProjectPath ?? null;

  useEffect(() => {
    if (view !== 'conversation' || !dir || !threadId || !sessionId || pending) return;
    const cacheKey = JSON.stringify([dir, threadId]);
    if (readThreadCache(cacheKey)) return;
    return preloadThreadProjection(dir, threadId, threadProjectionScope(cacheKey, sessionKey, sessionId, running));
  }, [dir, pending, running, sessionId, sessionKey, threadId, view]);

  // Warm the right pane too, so splitting does not wait on its first read.
  const secondaryDir = secondary?.dir;
  const secondaryThreadId = secondary?.threadId;
  const secondarySessionId = secondary?.sessionId;
  const secondarySessionKey = secondary?.sessionIds.join('|') ?? '';
  const secondaryPending = secondary?.pending;
  const secondaryRunning = secondary?.running ?? false;
  useEffect(() => {
    if (view !== 'conversation' || !secondaryDir || !secondaryThreadId || !secondarySessionId || secondaryPending) return;
    const cacheKey = JSON.stringify([secondaryDir, secondaryThreadId]);
    if (readThreadCache(cacheKey)) return;
    return preloadThreadProjection(
      secondaryDir,
      secondaryThreadId,
      threadProjectionScope(cacheKey, secondarySessionKey, secondarySessionId, secondaryRunning),
    );
  }, [secondaryDir, secondaryPending, secondaryRunning, secondarySessionId, secondarySessionKey, secondaryThreadId, view]);

  // A restored right pane whose thread no longer exists falls back to the
  // single view instead of leaving an empty half-canvas.
  useEffect(() => {
    if (view !== 'conversation' || !split.active || !split.secondaryConversationId || loading) return;
    if (restoreSplitView(split, conversations.map((c) => c.threadId)).active) return;
    closeSplit();
  }, [closeSplit, conversations, loading, split, view]);

  const secondaryStreaming = isLiveConversation(secondary);

  /** Abort the right pane's run. The left pane keeps AgentWorkspace's own
   *  handler so the single-view path is unchanged. */
  const stopSecondary = useCallback(() => {
    if (!secondary) return;
    const ids = [...new Set([secondary.sessionId, ...secondary.sessionIds])].filter(Boolean);
    if (ids.length === 0 || ids[0].startsWith('pending-')) return;
    void Promise.allSettled(ids.map((id) => harnessAbort(id))).then((results) => {
      const failed = results.filter((result) => result.status === 'rejected');
      if (failed.length !== ids.length) return;
      const reason = failed[0]?.status === 'rejected' ? String(failed[0].reason) : 'unknown error';
      useAgentWindowStore.getState().showSyncNote(`Could not abort this run: ${reason}`);
    });
  }, [secondary]);

  const splitVisible = view === 'conversation' && Boolean(active) && split.active;

  // A composer focus request is delivered once, to the pane that was focused
  // when it happened. Passing the raw tick to both panes would make the other
  // composer steal focus the next time its pane is clicked (the tick prop
  // would change from 0 back to the old value).
  const [paneFocusTicks, setPaneFocusTicks] = useState<{ primary: number; secondary: number }>({
    primary: 0,
    secondary: 0,
  });
  const lastFocusTickRef = useRef(focusTick);
  useEffect(() => {
    if (focusTick === lastFocusTickRef.current) return;
    lastFocusTickRef.current = focusTick;
    const pane = splitVisible ? split.focusedPane : 'primary';
    setPaneFocusTicks((previous) => ({ ...previous, [pane]: focusTick }));
  }, [focusTick, split.focusedPane, splitVisible]);

  useEffect(() => {
    const current = renderedViewRef.current;
    if (view === current) {
      // Returned to what is already on screen (or an effect replay): cancel a
      // pending swap. A half-faded surface returns to rest instead of blinking.
      pendingViewRef.current = null;
      setContentPhase((phase) => (phase === 'out' ? 'idle' : phase));
      return;
    }
    if (reduceMotion) {
      pendingViewRef.current = null;
      renderedViewRef.current = view;
      setRenderedView(view);
      setContentPhase('idle');
      return;
    }
    if (isHomeSurface(view) && isHomeSurface(current)) {
      pendingViewRef.current = view;
      setContentPhase('out');
      return;
    }
    pendingViewRef.current = null;
    renderedViewRef.current = view;
    setRenderedView(view);
    setContentPhase(isHomeSurface(view) ? 'in' : 'idle');
  }, [view, reduceMotion]);

  useEffect(() => {
    if (contentPhase === 'out') {
      const timer = window.setTimeout(() => {
        const target = pendingViewRef.current;
        if (target) {
          pendingViewRef.current = null;
          renderedViewRef.current = target;
          setRenderedView(target);
        }
        setContentPhase('in');
      }, HOME_FADE_OUT_MS);
      return () => window.clearTimeout(timer);
    }
    if (contentPhase === 'in') {
      const timer = window.setTimeout(() => setContentPhase('idle'), HOME_FADE_IN_MS);
      return () => window.clearTimeout(timer);
    }
  }, [contentPhase]);

  const key = renderedView === 'conversation' && active
    ? JSON.stringify([active.dir, active.threadId])
    : renderedView;
  const showBackdrop = isHomeSurface(view);
  const animateWholeSlot = !isHomeSurface(renderedView);

  return (
    <div className="haw-canvas">
      <HomeBackdrop active={showBackdrop} />
      <AnimatePresence initial={false}>
        <motion.div
          key={key}
          className={`haw-canvas-slot${
            contentPhase === 'out' ? ' is-home-leaving' : contentPhase === 'in' ? ' is-home-entering' : ''
          }`}
          initial={contentPhase !== 'idle' || renderedView === 'conversation' ? false : { opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={{ duration: animateWholeSlot ? 0.18 : 0, ease: EASE_SNAPPY }}
        >
          {view === 'crew' && (
            <CrewChatView botId={crewBotId} />
          )}
          {view === 'bots' && (
            <Suspense fallback={<CanvasLoading label="Opening bots" />}>
              <BotsWorkspace
                initialBotId={crewBotId}
                runningThreadIds={
                  new Set(
                    conversations
                      .filter((conversation) => conversation.running)
                      .map((conversation) => conversation.threadId),
                  )
                }
              />
            </Suspense>
          )}
          {renderedView === 'dashboard' && (
            <DashboardView conversations={conversations} showBackdrop={false} />
          )}
          {view === 'cloud' && (
            <Suspense fallback={<CanvasLoading label="Opening Aleph Cloud" />}>
              <CloudAgentView initialThreadId={automationThread} />
            </Suspense>
          )}
          {(view === 'inbox' || view === 'tasks') && (
            <Suspense fallback={<CanvasLoading label="Opening inbox" />}>
              <InboxView conversations={conversations} />
            </Suspense>
          )}
          {view === 'vanta' && <Suspense fallback={<CanvasLoading label="Opening Vanta graph" />}><VantaView /></Suspense>}
          {view === 'scm' && <Suspense fallback={<CanvasLoading label="Opening Source Control" />}><ScmView /></Suspense>}
          {view === 'prototype' && (
            <Suspense fallback={<CanvasLoading label="Opening Artifacts" />}>
              <ArtifactWorkspace projectDir={artifactDir} />
            </Suspense>
          )}
          {view === 'rooms' && (
            <Suspense fallback={<CanvasLoading label="Opening rooms" />}>
              <RoomsWorkspace
                projectDir={roomsDir}
                initialRoomId={openRoomId}
                projects={projects}
                lastProjectPath={lastProjectPath}
                onRoomSelected={setOpenRoomId}
                onOpenArtifacts={() => useAgentWindowStore.getState().setView('prototype')}
              />
            </Suspense>
          )}
          {view === 'conversation' && active && (
            <Suspense fallback={<CanvasLoading label="Opening conversation" />}>
              <ConversationLayout split={splitVisible} hostRef={setWorkspaceHost}>
              <SplitPanes
                active={splitVisible}
                ratio={split.ratio}
                onRatioCommit={setSplitRatio}
                focused={splitVisible ? split.focusedPane : null}
                onFocusPane={focusSplitPane}
                primary={(
                  <ConversationView
                    conversation={active}
                    streaming={streaming}
                    onStop={onStop}
                    focusTick={paneFocusTicks.primary}
                      pane="primary"
                      workspaceHost={workspaceHost}
                    splitActive={splitVisible}
                      focused={!splitVisible || !secondary || split.focusedPane === 'primary'}
                    onSplit={toggleSplit}
                  />
                )}
                secondary={splitVisible ? (
                  secondary ? (
                    <ConversationView
                      conversation={secondary}
                      streaming={secondaryStreaming}
                      onStop={stopSecondary}
                      focusTick={paneFocusTicks.secondary}
                      pane="secondary"
                      workspaceHost={workspaceHost}
                      splitActive
                      focused={split.focusedPane === 'secondary'}
                      onClosePane={closeSplit}
                    />
                  ) : split.secondaryConversationId && loading ? (
                    <CanvasLoading label="Opening conversation" />
                  ) : (
                    <SplitPicker
                      conversations={conversations}
                      excludeThreadId={active.threadId}
                      onPick={setSplitConversation}
                      onClose={closeSplit}
                    />
                  )
                ) : null}
              />
              </ConversationLayout>
            </Suspense>
          )}
          {view === 'conversation' && !active && (loading ? (
            <CanvasLoading label="Opening conversation" />
          ) : (
            <div className="haw-canvas-failure">
              <span className="haw-canvas-failure-title">This conversation is unavailable</span>
              <button type="button" className="haw-mini-btn" onClick={closeConversation}>Return home</button>
            </div>
          ))}
          {(renderedView === 'home' || renderedView === 'history') && (
            <HomeView
              streaming={streaming}
              onStop={onStop}
              focusTick={focusTick}
              showBackdrop={false}
            />
          )}
        </motion.div>
      </AnimatePresence>
    </div>
  );
}
