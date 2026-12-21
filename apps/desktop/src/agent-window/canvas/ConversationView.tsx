import { createPortal } from 'react-dom';
import { Component, useEffect, useState, type ReactNode } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  DotsThreeIcon as MoreHorizontalIcon,
  SidebarSimpleIcon as PanelRightIcon,
  ArrowUUpLeftIcon as UndoIcon,
  BookmarkSimpleIcon as Bookmark01Icon,
  QuotesIcon as QuoteDownIcon,
  ArrowDownIcon as ArrowDown02Icon,
  SquareSplitHorizontalIcon,
  DesktopIcon as ComputerIcon,
  FolderIcon,
  GearIcon,
  GlobeIcon,
  ShareNetworkIcon,
} from '@phosphor-icons/react';
import { BotAvatar } from '../../components/BotAvatar';
import { botList, type BotProfile } from '../../lib/api/bots';
import { FONTS } from '../../components/agentic/constants';
import { RunDetail, DagDetail } from '../../components/agents/shared/AgentRunViews';
import SessionDetailsPopover from './SessionDetailsPopover';
import EvoStrategyChip from '../evo/EvoStrategyChip';
import ChatMinimap from './ChatMinimap';
import RightPanel from '../right/RightPanel';
import type { ConversationItem } from '../conversations/useConversations';
import PlanEditor from '../plan/PlanEditor';
import { ContextUsage } from '../../components/ai-elements/context';
import { EASE_SNAPPY, Transcript } from './conversation/Transcript';
import { ComposerDock } from './conversation/ComposerDock';
import { useConversationController } from './conversation/useConversationController';
import { useAgentWindowStore } from '../agentStore';

/**
 * ConversationView - a single session thread: back/forward-fed header, a
 * reading column that anchors to the top and grows downward, a collapsible right
 * run-dock reusing the shared RunDetail/DagDetail views, and a composer docked
 * to the bottom of the viewport on the same measure as the prose.
 */

/** The agent window has no root error boundary, so one throw in the thread
 *  body or run dock would blank the whole window. */
class ConversationBoundary extends Component<
  { children: ReactNode; name: string; onRetry?: () => void },
  { error: string | null }
> {
  state = { error: null as string | null };
  static getDerivedStateFromError(e: Error) {
    return { error: e instanceof Error ? e.message : String(e) };
  }
  render() {
    if (this.state.error) {
      return (
        <div style={{ padding: 16, display: 'flex', flexDirection: 'column', gap: 8, alignItems: 'flex-start' }}>
          <span style={{ fontSize: 11, fontFamily: FONTS.mono, color: 'var(--error)' }}>{this.props.name} error</span>
          <span style={{ fontSize: 10, fontFamily: FONTS.mono, color: 'var(--text-dim)', wordBreak: 'break-word' }}>
            {this.state.error}
          </span>
          <button
            type="button"
            onClick={() => {
              this.setState({ error: null });
              try {
                this.props.onRetry?.();
              } catch {
                // The refetch reports its own error; keep the boundary retryable.
              }
            }}
            style={{
              background: 'var(--overlay-hover)',
              border: 'none',
              borderRadius: 6,
              padding: '3px 10px',
              color: 'var(--text-dim)',
              fontSize: 10,
              fontFamily: FONTS.mono,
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




export interface ConversationViewProps {
  conversation: ConversationItem;
  streaming: boolean;
  onStop: () => void;
  focusTick: number;
  /** Split-view wiring. Omitted, the view behaves as the single conversation. */
  pane?: 'primary' | 'secondary';
  splitActive?: boolean;
  focused?: boolean;
  /** Header split toggle: activate or leave split view. */
  onSplit?: () => void;
  /** Right-pane header X: return to single view. */
  onClosePane?: () => void;
  workspaceHost?: HTMLDivElement | null;
}



export default function ConversationView({
  conversation,
  streaming,
  onStop,
  focusTick,
  pane = 'primary',
  splitActive = false,
  focused = true,
  onSplit,
  onClosePane,
  workspaceHost,
}: ConversationViewProps) {
  const {
    dockOpen,
    setDockOpen,
    executionMode,
    reconcile,
    runVisible,
    canSteer,
    selectedModel,
    projectName,
    sections,
    liveText,
    liveReasoning,
    setAnsweredQuestionKey,
    setRemoteCredential,
    setDismissedRemote,
    heldReply,
    pendingReasoning,
    steerEchoes,
    localEchoes,
    starting,
    panelOpen,
    panelTabs,
    panelActive,
    panelRecentClosed,
    openWorkspacePanel,
    closeWorkspacePanel,
    openWorkspaceTab,
    closeWorkspaceTab,
    setWorkspaceTab,
    reviewRequest,
    graphTarget,
    flowTarget,
    openReview,
    findInGraph,
    errorCopied,
    setErrorCopied,
    selectionMenu,
    quoteRequest,
    seedRequest,
    seedComposer,
    setPlanPendingId,
    setPlanHandled,
    planEditorOpen,
    setPlanEditorOpen,
    planPreview,
    setPlanPreview,
    atBottom,
    moreOpen,
    setMoreOpen,
    stalled,
    recovery,
    checkpointBusy,
    loadError,
    historyLoading,
    fileStats,
    bodyRef,
    activeWorktree,
    loadThread,
    retryThread,
    failure,
    pendingPlan,
    activePlanGoal,
    approvePlan,
    rejectPlan,
    hint,
    configFailure,
    quoteSelection,
    handleScroll,
    openComponent,
    jumpToLatest,
    messages,
    lastRunRow,
    terminalNoReply,
    dockedQuestion,
    remoteKey,
    activeRemote,
    unmatchedTools,
    userMessages,
    currentTool,
    jumpToMessage,
    lastUserMessage,
    visionFailure,
    canResendVision,
    latestUsage,
    currentContextSnapshot,
    threadChangedFiles,
    minimapMessages,
    rowInitial,
    liveStoredWork,
    orderedActivityRuns,
    handleSubmit,
    submitFromComposer,
    handleSendReview,
    handleAnswer,
    handleSendGraphNote,
    handleSteer,
    queuedForThread,
    cancelQueued,
    handleOpenInIde,
    openReadInIde,
    commands,
    handleRevert,
    handleCheckpoint,
    restoreCheckpoint,
    matchedRun,
    inspectWorker,
    matchedDag,
    showDock,
  } = useConversationController({ conversation, streaming, onStop, uiActive: focused });

  // The workspace panel and the run dock are global surfaces. In split view
  // only the focused pane owns them, so they never render twice or fight.
  const ownsGlobalDocks = !splitActive || focused;
  const dockVisible = showDock && ownsGlobalDocks;

  // A thread owned by a Crew bot reads as that captain's conversation:
  // centred identity header, name-labelled replies and "Message <name>".
  const [captain, setCaptain] = useState<BotProfile | null>(null);
  useEffect(() => {
    let alive = true;
    Promise.resolve()
      .then(() => botList())
      .then((list) => {
        if (!alive) return;
        setCaptain(
          (Array.isArray(list) ? list : []).find(
            (bot) => bot.thread_id && bot.thread_id === conversation.threadId,
          ) ?? null,
        );
      })
      .catch(() => {
        if (alive) setCaptain(null);
      });
    return () => {
      alive = false;
    };
  }, [conversation.threadId]);

  const openCaptainSettings = () => {
    window.dispatchEvent(new CustomEvent('haru:open-crew', { detail: { botId: captain?.id } }));
  };
  const shareCaptain = () => {
    try {
      void navigator.clipboard?.writeText(conversation.threadId).catch(() => {});
    } catch {
      /* clipboard is optional */
    }
    useAgentWindowStore.getState().showSyncNote('Crew link copied');
  };

  // The panel is unmounted once its 220ms close animation ends: a closed dock
  // must not keep a browser or a file watcher alive, and the persisted strip
  // must not boot those surfaces at launch. The tab state itself lives in the
  // store and prefs, so reopening restores it.
  const [panelMounted, setPanelMounted] = useState(panelOpen);
  useEffect(() => {
    if (panelOpen) {
      setPanelMounted(true);
      return;
    }
    const timer = window.setTimeout(() => setPanelMounted(false), 220);
    return () => window.clearTimeout(timer);
  }, [panelOpen]);

  return (
    <div
      className="haw-conversation"
      data-split-pane={splitActive ? pane : undefined}
    >
      <div className="haw-conv-main">
        <div className="haw-conv-chat" data-captain={captain ? 'true' : undefined}>
          {/* Header: a compact thread tab plus the new-thread action on the
          left, context and thread actions on the right. */}
          <header className={`haw-conv-header${captain ? ' is-captain' : ''}`}>
            <div className="haw-conv-header-inner">
              <div className="haw-conv-actions">
                <EvoStrategyChip
                  dir={conversation.dir}
                  threadId={conversation.threadId}
                  sessionIds={conversation.sessionIds}
                />
                {(latestUsage || currentContextSnapshot || selectedModel) && (
                  <ContextUsage
                    used={latestUsage?.prompt_tokens}
                    output={latestUsage?.completion_tokens}
                    total={latestUsage?.total_tokens}
                    modelId={conversation.model}
                    runProvider={conversation.provider}
                    dir={conversation.dir}
                    threadId={conversation.threadId}
                    sessionId={conversation.sessionId}
                    snapshot={currentContextSnapshot}
                  />
                )}
                <SessionDetailsPopover
                  conversation={conversation}
                  onOpenReview={openReview}
                  onCreateCheckpoint={() => void handleCheckpoint()}
                />
                {onSplit && (
                  <button
                    type="button"
                    className={`haw-icon-btn${splitActive ? ' haw-active' : ''}`}
                    title={splitActive ? 'Exit split view' : 'Split view'}
                    aria-label="Split view"
                    aria-pressed={splitActive}
                    data-tip={splitActive ? 'Exit split view' : 'Split view'}
                    onClick={onSplit}
                  >
                    <PhosphorIcon
                      icon={SquareSplitHorizontalIcon}
                      size={18}
                      strokeWidth={1.7}
                      color="currentColor"
                      filled={splitActive}
                    />
                  </button>
                )}
                <div className="haw-conv-more">
                  <button
                    type="button"
                    className={`haw-icon-btn${moreOpen ? ' haw-active' : ''}`}
                    title="More actions"
                    aria-haspopup="menu"
                    aria-expanded={moreOpen}
                    onClick={() => setMoreOpen((v) => !v)}
                  >
                    <PhosphorIcon icon={MoreHorizontalIcon} size={20} strokeWidth={1.7} color="currentColor" />
                  </button>
                  {moreOpen && (
                    <div className="haw-conv-more-menu" role="menu">
                      {ownsGlobalDocks && (matchedRun || matchedDag) && (
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            setDockOpen(!dockOpen);
                            setMoreOpen(false);
                          }}
                        >
                          <PhosphorIcon
                            icon={PanelRightIcon}
                            size={17}
                            strokeWidth={1.7}
                            color="currentColor"
                            mirrored
                            filled={showDock}
                          />
                          {showDock ? 'Hide activity' : 'Show activity'}
                        </button>
                      )}
                      {streaming && (
                        <button
                          type="button"
                          role="menuitem"
                          onClick={() => {
                            setMoreOpen(false);
                            onStop();
                          }}
                        >
                          <PhosphorIcon icon={Cancel01Icon} size={17} strokeWidth={1.7} color="currentColor" />
                          Abort run
                        </button>
                      )}
                      <button
                        type="button"
                        role="menuitem"
                        disabled={conversation.running || checkpointBusy}
                        onClick={() => {
                          setMoreOpen(false);
                          void handleCheckpoint();
                        }}
                      >
                        <PhosphorIcon icon={Bookmark01Icon} size={17} strokeWidth={1.7} color="currentColor" />
                        {checkpointBusy ? 'Saving checkpoint…' : 'Create checkpoint'}
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        disabled={conversation.running}
                        onClick={() => {
                          setMoreOpen(false);
                          void handleRevert();
                        }}
                      >
                        <PhosphorIcon icon={UndoIcon} size={17} strokeWidth={1.7} color="currentColor" />
                        Restore files
                      </button>
                    </div>
                  )}
                </div>
                {pane === 'primary' && (
                  <button
                    type="button"
                    className="haw-icon-btn haw-workspace-toggle"
                    aria-label="Workspace panel"
                    title={panelOpen ? 'Hide workspace panel' : 'Show workspace panel'}
                    aria-controls={panelOpen ? 'haw-workspace-side-panel' : undefined}
                    aria-expanded={panelOpen}
                    data-tip={panelOpen ? 'Hide workspace panel' : 'Show workspace panel'}
                    onClick={() => {
                      if (panelOpen) closeWorkspacePanel();
                      else {
                        setDockOpen(false);
                        openWorkspacePanel();
                      }
                    }}
                  >
                    <PhosphorIcon icon={PanelRightIcon} size={17} strokeWidth={1.7}
                      color="currentColor" mirrored filled={panelOpen} />
                  </button>
                )}
                {pane === 'secondary' && onClosePane && (
                  <button
                    type="button"
                    className="haw-icon-btn haw-conv-pane-close"
                    title="Close split pane"
                    aria-label="Close split pane"
                    data-tip="Close split pane"
                    onClick={onClosePane}
                  >
                    <PhosphorIcon icon={Cancel01Icon} size={17} strokeWidth={1.7} color="currentColor" />
                  </button>
                )}
              </div>
            </div>
          </header>

          {/* Body + dock */}
          <ConversationBoundary name="Thread" onRetry={retryThread}>
            <div className="haw-conv-body-row">
              <div className="haw-conv-scroll" ref={bodyRef} onScroll={handleScroll}>
                {captain && (
                  <div className="haw-captain-header">
                    <div className="haw-captain-avatar">
                      <BotAvatar id={captain.id} avatar={captain.avatar} size={64} />
                    </div>
                    <h2 className="haw-captain-name">{captain.name}</h2>
                    <div className="haw-captain-meta">
                      <span className="haw-captain-meta-item">
                        <PhosphorIcon icon={FolderIcon} size={14} strokeWidth={1.7} color="currentColor" />
                        {projectName}
                      </span>
                      <span className="haw-captain-meta-item">
                        <PhosphorIcon icon={ComputerIcon} size={14} strokeWidth={1.7} color="currentColor" />
                        This computer
                        <i className="haw-captain-dot" aria-hidden="true" />
                      </span>
                      <span className="haw-captain-meta-item">
                        <PhosphorIcon icon={GlobeIcon} size={14} strokeWidth={1.7} color="currentColor" />
                        Only you
                      </span>
                    </div>
                    <div className="haw-captain-actions">
                      <button type="button" onClick={openCaptainSettings}>
                        <PhosphorIcon icon={GearIcon} size={14} strokeWidth={1.7} color="currentColor" />
                        Settings
                      </button>
                      <button type="button" onClick={shareCaptain}>
                        <PhosphorIcon icon={ShareNetworkIcon} size={14} strokeWidth={1.7} color="currentColor" />
                        Share
                      </button>
                    </div>
                  </div>
                )}
                <Transcript
                  conversation={conversation}
                  rows={orderedActivityRuns}
                  messages={messages}
                  userMessages={userMessages}
                  loadError={loadError}
                  onRetryLoad={() => void loadThread()}
                  starting={starting}
                  historyLoading={historyLoading}
                  heldReply={heldReply}
                  localEchoes={localEchoes}
                  steerEchoes={steerEchoes}
                  pendingPlan={pendingPlan}
                  pendingReasoning={pendingReasoning}
                  liveReasoning={liveReasoning}
                  liveText={liveText}
                  unmatchedTools={unmatchedTools}
                  liveStoredWork={liveStoredWork}
                  stalled={stalled}
                  recovery={recovery}
                  currentTool={currentTool}
                  failure={failure}
                  streaming={streaming}
                  reconcilePhase={reconcile.phase}
                  hint={hint}
                  configFailure={configFailure}
                  visionFailure={visionFailure}
                  canResendVision={canResendVision}
                  lastUserMessage={lastUserMessage}
                  threadChangedFiles={threadChangedFiles}
                  errorCopied={errorCopied}
                  onErrorCopied={setErrorCopied}
                  onSubmit={(text, meta) => void handleSubmit(text, meta)}
                  onAnswer={handleAnswer}
                  activeWorktree={activeWorktree}
                  fileStats={fileStats}
                  onFindFile={findInGraph}
                  onOpenRead={openReadInIde}
                  onOpenComponent={openComponent}
                  onOpenReview={openReview}
                  onRestoreCheckpoint={restoreCheckpoint}
                  rowInitial={rowInitial}
                  terminalNoReply={terminalNoReply}
                  lastRunRow={lastRunRow}
                  captain={captain ? { id: captain.id, name: captain.name, avatar: captain.avatar } : null}
                />
              </div>

              <AnimatePresence initial={false}>
                {dockVisible && (
                  <motion.div
                    className="haw-conv-dock"
                    initial={{ width: 0, opacity: 0 }}
                    animate={{ width: 380, opacity: 1 }}
                    exit={{ width: 0, opacity: 0 }}
                    transition={{ duration: 0.18, ease: EASE_SNAPPY }}
                    style={{ overflow: 'hidden', borderLeft: '1px solid var(--border-subtle)' }}
                  >
                    <div style={{ width: 380, height: '100%' }}>
                      <ConversationBoundary name="Run detail">
                        {matchedDag ? (
                          <DagDetail dag={matchedDag} onClose={() => setDockOpen(false)} />
                        ) : matchedRun ? (
                          <RunDetail key={matchedRun.id} run={matchedRun} onClose={() => setDockOpen(false)} />
                        ) : null}
                      </ConversationBoundary>
                    </div>
                  </motion.div>
                )}
              </AnimatePresence>

              {!atBottom && (
                <button
                  type="button"
                  className="haw-conv-jump"
                  style={{ left: `calc(50% - ${dockVisible ? 205 : 15}px)` }}
                  title="Jump to latest"
                  aria-label="Jump to latest"
                  onClick={jumpToLatest}
                >
                  <PhosphorIcon icon={ArrowDown02Icon} size={16} strokeWidth={1.9} color="currentColor" />
                </button>
              )}
            </div>
          </ConversationBoundary>

          <ComposerDock
            onInspectWorker={inspectWorker}
            streaming={streaming}
            reconcile={reconcile}
            onStop={onStop}
            queuedForThread={queuedForThread}
            cancelQueued={cancelQueued}
            activeRemote={activeRemote}
            remoteKey={remoteKey}
            setDismissedRemote={setDismissedRemote}
            setRemoteCredential={setRemoteCredential}
            dockedQuestion={dockedQuestion}
            setAnsweredQuestionKey={setAnsweredQuestionKey}
            submitFromComposer={submitFromComposer}
            pendingPlan={pendingPlan}
            activePlanGoal={activePlanGoal}
            planPreview={planPreview}
            approvePlan={approvePlan}
            setPlanEditorOpen={setPlanEditorOpen}
            rejectPlan={rejectPlan}
            starting={starting}
            executionMode={executionMode}
            sections={sections}
            handleSubmit={handleSubmit}
            canSteer={canSteer}
            handleSteer={handleSteer}
            quoteRequest={quoteRequest}
            seedRequest={seedRequest}
            runVisible={runVisible}
            focusTick={focused ? focusTick : 0}
            conversation={conversation}
            captainName={captain?.name ?? null}
            captainModel={captain?.model ?? conversation.model ?? null}
            totalTokens={latestUsage?.total_tokens ?? null}
          />
          <ChatMinimap messages={minimapMessages} scrollRef={bodyRef} onJump={jumpToMessage} />
        </div>

        {ownsGlobalDocks && workspaceHost && panelMounted && panelTabs.length > 0 && createPortal(
                    <RightPanel
                      reviewRequest={reviewRequest}
                      graphTarget={graphTarget}
                      flowTarget={flowTarget}
                      conversation={conversation}
                      worktree={activeWorktree}
                      commands={commands}
                      tabs={panelTabs}
                      active={panelActive}
                      recentlyClosed={panelRecentClosed}
                      onOpenTab={openWorkspaceTab}
                      onCloseTab={closeWorkspaceTab}
                      onActivateTab={setWorkspaceTab}
                      onClose={closeWorkspacePanel}
                      onSendComments={handleSendReview}
                      onSendNote={handleSendGraphNote}
                      onOpenInIde={handleOpenInIde}
                      fallbackFiles={threadChangedFiles}
                    />,
          workspaceHost,
        )}

        {planEditorOpen && pendingPlan && (
          <PlanEditor
            conversation={conversation}
            sessionId={pendingPlan}
            goalTitle={activePlanGoal}
            onClose={() => setPlanEditorOpen(false)}
            onSeed={seedComposer}
            onApproved={() => {
              setPlanHandled(pendingPlan);
              setPlanPendingId(null);
              setPlanPreview(null);
              setPlanEditorOpen(false);
              window.setTimeout(() => void loadThread(), 500);
            }}
          />
        )}

        <AnimatePresence>
          {selectionMenu && (
            <motion.div
              className="haw-selection-toolbar"
              role="toolbar"
              aria-label="Selection actions"
              style={{ left: selectionMenu.x, top: selectionMenu.y }}
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.12, ease: EASE_SNAPPY }}
              onMouseDown={(event) => event.preventDefault()}
            >
              <button type="button" onClick={quoteSelection}>
                <PhosphorIcon icon={QuoteDownIcon} size={13} strokeWidth={1.8} color="currentColor" />
                Quote
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}

// Session details and minimap wiring.
