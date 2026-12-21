import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { XIcon as Cancel01Icon } from '@phosphor-icons/react';
import { QuestionCard, type QuestionSpec } from '../../../components/ai-elements/question';
import { Queue, QueueItem, QueueList, QueueSection } from '../../../components/ai-elements/queue';
import ComposerShell, { type ComposerSubmitMeta } from '../../composer/ComposerShell';
import WorkPill from '../../chrome/WorkPill';
import RemoteCredentialCard, { type RemoteCredentialRequest } from '../RemoteCredentialCard';
import PlanApprovalCard from '../../plan/PlanApprovalCard';
import TodoPanel from '../../plan/TodoPanel';
import { useAgentPrefs } from '../../prefs';
import type { HarnessTaskSection } from '../../../lib/api/harness';
import type { ExecutionPlan } from '../../../lib/agent/plan-store';
import type { PendingConversation } from '../../agentStore';
import type { ConversationItem } from '../../conversations/useConversations';
import type { RunReconcilePhase } from '../../conversations/runReconciliation';
import { EASE_SNAPPY } from './Transcript';

export interface ComposerDockProps {
  streaming: boolean;
  reconcile: {
    phase: RunReconcilePhase;
    checking: boolean;
    error: string | null;
    checkNow: () => Promise<void>;
  };
  onStop: () => void;
  queuedForThread: PendingConversation[];
  cancelQueued: (sessionId: string) => void;
  activeRemote: RemoteCredentialRequest | null;
  remoteKey: string | null;
  setDismissedRemote: (key: string | null) => void;
  setRemoteCredential: (value: RemoteCredentialRequest | null) => void;
  dockedQuestion: { key: string; spec: QuestionSpec } | null;
  setAnsweredQuestionKey: (key: string | null) => void;
  submitFromComposer: (text: string, meta: ComposerSubmitMeta | undefined) => void;
  pendingPlan: string | null;
  activePlanGoal: string;
  planPreview: ExecutionPlan | null;
  approvePlan: () => void;
  setPlanEditorOpen: (open: boolean) => void;
  rejectPlan: () => void;
  starting: boolean;
  executionMode: 'plan' | 'work';
  sections: HarnessTaskSection[];
  handleSubmit: (text: string, meta: ComposerSubmitMeta | undefined) => void;
  canSteer: boolean;
  handleSteer: (text: string, meta?: ComposerSubmitMeta) => void;
  quoteRequest: { text: string; nonce: number } | null;
  seedRequest: { text: string; nonce: number } | null;
  runVisible: boolean;
  focusTick: number;
  conversation: ConversationItem;
  onInspectWorker?: (runId: string) => void;
  captainName?: string | null;
  captainModel?: string | null;
  totalTokens?: number | null;
}

function compactTokens(value: number): string {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1)}M`;
  if (value >= 1_000) return `${Math.round(value / 1_000)}K`;
  return String(value);
}

/**
 * The bottom dock: blocked-run banner, queued follow-ups, and the composer.
 * The composer and the blocking questionnaire share one stage - the input is
 * hidden while a card is up so the question owns the bottom of the window.
 */
export function ComposerDock({
  streaming,
  reconcile,
  onStop,
  queuedForThread,
  cancelQueued,
  activeRemote,
  remoteKey,
  setDismissedRemote,
  setRemoteCredential,
  dockedQuestion,
  setAnsweredQuestionKey,
  submitFromComposer,
  pendingPlan,
  activePlanGoal,
  planPreview,
  approvePlan,
  setPlanEditorOpen,
  rejectPlan,
  starting,
  executionMode,
  sections,
  handleSubmit,
  canSteer,
  handleSteer,
  quoteRequest,
  seedRequest,
  runVisible,
  focusTick,
  conversation,
  onInspectWorker,
  captainName,
  captainModel,
  totalTokens,
}: ComposerDockProps) {
  return (
    <>
      {/* Tool approvals, on the thread's measure and immediately above the
      composer. Without this the agentic window could not answer the gate:
      the Rust side blocks a gated tool for APPROVAL_TIMEOUT_MS (120s) and
      then fails it, so a `write_to_file` or `run_command` froze the window
      for two minutes with no prompt. */}
      <div className="haw-conv-composer-inner" style={{ paddingBottom: 8 }}>
        {streaming && (reconcile.phase === 'unknown' || reconcile.phase === 'stale') && (
          <div className="haw-run-reconcile" role="alert">
            <span>
              {reconcile.phase === 'stale'
                ? 'The backend reports no live run for this thread.'
                : `Run status could not be verified${reconcile.error ? `: ${reconcile.error}` : '.'}`}
            </span>
            <button
              type="button"
              className="haw-mini-btn"
              disabled={reconcile.checking}
              onClick={() => void reconcile.checkNow()}
            >
              {reconcile.checking ? 'Checking…' : 'Check status'}
            </button>
            <button type="button" className="haw-mini-btn" onClick={onStop}>
              Stop run
            </button>
          </div>
        )}
        {queuedForThread.length > 0 && (
          <div className="haw-conv-queue">
            <Queue>
              <QueueSection label="queued" count={queuedForThread.length} defaultOpen={queuedForThread.length <= 3}>
                <QueueList>
                  {queuedForThread.map((item) => (
                    <QueueItem
                      key={item.sessionId}
                      title={item.prompt}
                      actions={
                        <button
                          type="button"
                          className="haru-queue-cancel"
                          title="Cancel queued follow-up"
                          aria-label="Cancel queued follow-up"
                          onClick={() => void cancelQueued(item.sessionId)}
                        >
                          <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={2} color="currentColor" />
                        </button>
                      }
                    >
                      {item.prompt}
                    </QueueItem>
                  ))}
                </QueueList>
              </QueueSection>
            </Queue>
          </div>
        )}
      </div>

      {/* The composer and the blocking questionnaire share one dock. The
          input is hidden while the card is up so the question owns the
          bottom of the window, then it returns with the reply field. */}
      <div className="haw-conv-composer">
        <AnimatePresence mode="wait" initial={false}>
          {activeRemote ? (
            <motion.div
              key={`remote:${remoteKey}`}
              className="haw-question-stage"
              initial={{ opacity: 0, y: 24 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: 16 }}
              transition={{ duration: 0.22, ease: EASE_SNAPPY }}
            >
              <RemoteCredentialCard
                request={activeRemote}
                onDismiss={() => setDismissedRemote(remoteKey)}
                onSaved={() => {
                  const name = activeRemote.server_name;
                  const message =
                    activeRemote.kind === 'host_key'
                      ? `Host key trusted for ${name}. Retry the last remote command.`
                      : `SSH credential saved for ${name}. Retry the last remote command.`;
                  setDismissedRemote(remoteKey);
                  setRemoteCredential(null);
                  void submitFromComposer(message, undefined);
                }}
              />
            </motion.div>
          ) : dockedQuestion ? (
            <motion.div
              key={`question:${dockedQuestion.key}`}
              className="haw-question-stage"
              initial={{ opacity: 0, y: 24 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: 16 }}
              transition={{ duration: 0.22, ease: EASE_SNAPPY }}
            >
              <QuestionCard
                spec={dockedQuestion.spec}
                variant="docked"
                onAnswer={(answer) => void submitFromComposer(answer, undefined)}
                onDismiss={() => setAnsweredQuestionKey(dockedQuestion.key)}
              />
            </motion.div>
          ) : (
            <motion.div
              key="composer"
              className="haw-conv-composer-inner"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={{ duration: 0.16, ease: EASE_SNAPPY }}
            >
          <TodoPanel
            dir={conversation.dir}
            sessionId={conversation.sessionId}
            sessionIds={conversation.sessionIds}
          />
          <PlanApprovalCard
            pendingSessionId={pendingPlan}
            goal={activePlanGoal}
            plan={planPreview}
            onApprove={approvePlan}
            onEdit={() => setPlanEditorOpen(true)}
            onReject={rejectPlan}
          />
          {!streaming && !pendingPlan && !starting && executionMode === 'plan' && sections.some((s) => s.status === 'completed') && (
            <div className="haw-run-status-message" role="status" style={{ justifyContent: 'space-between' }}>
              <span>Plan mode active (read-only) — ready to apply changes?</span>
              <button
                type="button"
                className="haw-sched-run-btn"
                onClick={() => {
                  useAgentPrefs.getState().setExecutionMode('work');
                  void handleSubmit('Execute the plan outlined above step by step.', undefined);
                }}
              >
                Switch to Work & execute
              </button>
            </div>
          )}
          <WorkPill
            onInspect={onInspectWorker}
            key={conversation.threadId}
            threadId={conversation.threadId}
            sessionId={conversation.sessionId}
            sessionIds={conversation.sessionIds}
          />
          <ComposerShell
            projectRoot={conversation.dir}
            onSubmit={submitFromComposer}
            onSteer={canSteer ? handleSteer : undefined}
            onQueue={submitFromComposer}
            quote={quoteRequest}
            seed={seedRequest}
            streaming={runVisible}
            sendDisabled={starting && !runVisible}
            showStreamingStatus={false}
            onStop={onStop}
            allowStop
            focusTick={focusTick}
            compact
            draftKey={conversation.threadId}
            threadId={conversation.threadId}
            contextSessionId={conversation.sessionId}
            placeholder={
              runVisible
                ? canSteer
                  ? 'Steer this run or queue a follow-up'
                  : 'Queue a follow-up (steer needs a status check)'
                : captainName
                  ? `Message ${captainName}`
                  : executionMode === 'plan'
                    ? 'Ask Aleph to inspect & draft a plan (read-only)…'
                    : 'Ask anything, @ to mention, / for commands'
            }
          />
          {(captainName || (typeof totalTokens === 'number' && totalTokens > 0)) && (
            <div className="haw-captain-composer-meta">
              {captainName && (
                <span className="haw-captain-composer-model">{captainModel || 'Default model'}</span>
              )}
              <span className="haw-captain-composer-machine">This computer</span>
              {typeof totalTokens === 'number' && totalTokens > 0 && (
                <span className="haw-captain-composer-tokens">{compactTokens(totalTokens)} tokens</span>
              )}
            </div>
          )}
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </>
  );
}
