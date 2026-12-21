import { useCallback, useEffect, useRef, useState } from 'react';
import { PlanReview } from '../../components/PlanReview';
import { loadLatestPlan, savePlan, type ExecutionPlan } from '../../lib/agent/plan-store';
import { harnessApprovePlan, harnessRejectPlan } from '../../lib/api/harness';
import { planflowListTasks, planflowSaveTasks } from '../../lib/api/planflow';
import type { ConversationItem } from '../conversations/useConversations';
import { normalizePlanSteps, planToPrompt, planToTasks, tasksToPlan } from './planTasks';

/**
 * PlanEditor — the agent-window plan surface. It loads the project's planflow
 * task list, renders it through the shared PlanReview component, and persists
 * edits/reordering back to task.md before approving or revising the harness
 * plan gate.
 */
export default function PlanEditor({
  conversation,
  sessionId,
  goalTitle,
  onClose,
  onSeed,
  onApproved,
}: {
  conversation: ConversationItem;
  /** Plan-pending harness session, when this was opened from the gate. */
  sessionId?: string | null;
  goalTitle?: string;
  onClose: () => void;
  onSeed: (text: string) => void;
  onApproved: () => void;
}) {
  const effectiveGoal = (goalTitle || conversation.title || 'Plan').trim() || 'Plan';
  const [plan, setPlan] = useState<ExecutionPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A ref flips in the same tick as the click; the `busy` state only renders.
  const busyRef = useRef(false);

  const begin = useCallback(() => {
    if (busyRef.current) return false;
    busyRef.current = true;
    setBusy(true);
    return true;
  }, []);

  const end = useCallback(() => {
    busyRef.current = false;
    setBusy(false);
  }, []);

  useEffect(() => {
    let alive = true;
    void Promise.all([
      planflowListTasks(conversation.dir),
      loadLatestPlan(conversation.dir),
    ])
      .then(([tasks, saved]) => {
        if (!alive) return;
        setPlan(tasks.length > 0 ? tasksToPlan(tasks, effectiveGoal) : saved ?? tasksToPlan([], effectiveGoal));
      })
      .catch((e) => {
        if (!alive) return;
        setPlan(tasksToPlan([], effectiveGoal));
        setError(e instanceof Error ? e.message : String(e));
      });
    return () => {
      alive = false;
    };
  }, [conversation.dir, effectiveGoal]);

  const persist = useCallback(
    async (edited: ExecutionPlan) => {
      const normalized = { ...edited, steps: normalizePlanSteps(edited.steps) };
      await planflowSaveTasks(
        conversation.dir,
        edited.goal || effectiveGoal,
        planToTasks(normalized),
      );
      // Keep the plan-store artifact in sync for the editor and the IDE.
      await savePlan(conversation.dir, normalized).catch(() => {});
      return normalized;
    },
    [conversation.dir, effectiveGoal],
  );

  const approve = useCallback(
    async (edited: ExecutionPlan) => {
      if (!begin()) return;
      setError(null);
      try {
        await persist(edited);
        if (sessionId) await harnessApprovePlan(sessionId);
        onApproved();
        onClose();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        end();
      }
    },
    [begin, end, onApproved, onClose, persist, sessionId],
  );

  const revise = useCallback(async () => {
    if (!plan || !begin()) return;
    setError(null);
    try {
      const normalized = await persist(plan);
      // A settled gate (expired/approved in another surface) must not block a
      // revision: the plan is saved, so seed the composer either way.
      if (sessionId) await harnessRejectPlan(sessionId).catch(() => {});
      onSeed(planToPrompt(normalized));
      onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      end();
    }
  }, [begin, end, onClose, onSeed, persist, plan, sessionId]);

  if (!plan) {
    return (
      <div className="plan-review-overlay" role="dialog" aria-modal="true" aria-label="Loading plan">
        <div className="plan-review-modal plan-review-loading">Loading plan…</div>
      </div>
    );
  }

  return (
    <>
      <PlanReview
        plan={plan}
        editable
        onApprove={(edited) => void approve(edited)}
        onRevise={() => void revise()}
        onCancel={onClose}
        onStepReorder={(steps) => setPlan((current) => (current ? { ...current, steps } : current))}
      />
      {error && (
        <div className="plan-editor-error" role="alert">
          {error}
        </div>
      )}
      {busy && <div className="plan-editor-busy">Saving plan…</div>}
    </>
  );
}
