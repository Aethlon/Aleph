import { useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  XIcon as Cancel01Icon,
  FileTextIcon as FileEditIcon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import type { ExecutionPlan } from '../../lib/agent/plan-store';
import { extractAttachmentDisplay } from '../canvas/attachmentDisplay';

export interface PlanApprovalCardProps {
  /** Session id awaiting approval; `null` triggers the downward exit animation. */
  pendingSessionId: string | null;
  goal: string;
  plan: ExecutionPlan | null;
  onApprove: () => void | Promise<void>;
  onEdit: () => void;
  onReject: () => void | Promise<void>;
}

const SLIDE_EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];
const EXIT_EASE: [number, number, number, number] = [0.4, 0, 1, 1];

/**
 * Plan-gate approval surface anchored directly above the command input box.
 * Enters upward from behind the composer bar and exits downward cleanly as
 * soon as the user approves, cancels, or edits the plan.
 */
export default function PlanApprovalCard({
  pendingSessionId,
  goal,
  plan,
  onApprove,
  onEdit,
  onReject,
}: PlanApprovalCardProps) {
  const [stepsExpanded, setStepsExpanded] = useState(true);
  const [busy, setBusy] = useState<'approve' | 'reject' | null>(null);
  // A ref, not the state value: two clicks in the same tick both see the same
  // stale `busy` state. The ref flips immediately, so the gate is answered once.
  const busyRef = useRef(false);

  const steps = plan?.steps ?? [];
  const visibleSteps = steps.slice(0, 6);
  const remainingCount = Math.max(0, steps.length - visibleSteps.length);
  const cleanGoal = extractAttachmentDisplay(goal).text.trim() || 'Review proposed execution plan';

  const handleApprove = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy('approve');
    try {
      await onApprove();
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  const handleReject = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy('reject');
    try {
      await onReject();
    } finally {
      busyRef.current = false;
      setBusy(null);
    }
  };

  return (
    <AnimatePresence initial={false}>
      {pendingSessionId && (
        <motion.section
          key={pendingSessionId}
          className="haw-plan-gate"
          role="region"
          aria-label="Plan ready for approval"
          initial={{ opacity: 0, y: 20, scale: 0.985 }}
          animate={{
            opacity: 1,
            y: 0,
            scale: 1,
            transition: { duration: 0.22, ease: SLIDE_EASE },
          }}
          exit={{
            opacity: 0,
            y: 16,
            scale: 0.985,
            transition: { duration: 0.16, ease: EXIT_EASE },
          }}
        >
          <div className="haw-plan-gate-top">
            <div className="haw-plan-gate-head">
              <div className="haw-plan-gate-badges">
                <span className="haw-plan-gate-pill">
                  <span className="haw-plan-gate-dot" aria-hidden="true" />
                  Plan ready
                </span>
                {steps.length > 0 && (
                  <button
                    type="button"
                    className="haw-plan-gate-count"
                    onClick={() => setStepsExpanded((prev) => !prev)}
                    aria-expanded={stepsExpanded}
                    title={stepsExpanded ? 'Collapse steps' : 'Expand steps'}
                  >
                    <span>
                      {steps.length} {steps.length === 1 ? 'step' : 'steps'}
                    </span>
                    <PhosphorIcon
                      icon={ArrowDown01Icon}
                      size={11}
                      strokeWidth={1.9}
                      color="currentColor"
                      style={{
                        transform: stepsExpanded ? 'rotate(180deg)' : 'rotate(0deg)',
                        transition: 'transform 0.16s ease-out',
                      }}
                    />
                  </button>
                )}
              </div>
            </div>

            <div className="haw-plan-gate-summary">
              <p className="haw-plan-gate-goal" title={cleanGoal}>
                {cleanGoal}
              </p>
              <span className="haw-plan-gate-sub">
                Paused before writing files — review steps or approve to execute.
              </span>
            </div>
          </div>

          <AnimatePresence initial={false}>
            {stepsExpanded && visibleSteps.length > 0 && (
              <motion.ol
                className="haw-plan-gate-steps"
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto', transition: { duration: 0.2, ease: SLIDE_EASE } }}
                exit={{ opacity: 0, height: 0, transition: { duration: 0.14, ease: EXIT_EASE } }}
              >
                {visibleSteps.map((step, idx) => {
                  const reqLines =
                    step.requirements
                      ?.split('\n')
                      .map((line) => line.trim())
                      .filter(Boolean) ?? [];
                  const deps = step.dependencies?.filter((dep) => typeof dep === 'number') ?? [];
                  return (
                    <li key={`${step.step_index}:${step.description}`} className="haw-plan-gate-step">
                      <span className="haw-plan-gate-idx">
                        {idx + 1}
                      </span>
                      <div className="haw-plan-gate-step-copy">
                        <span className="haw-plan-gate-step-label" title={step.description}>
                          {step.description}
                        </span>
                        {reqLines.map((line, lineIndex) => (
                          <span key={`${idx}:${lineIndex}`} className="haw-plan-gate-step-req" title={line}>
                            {line}
                          </span>
                        ))}
                        {deps.length > 0 && (
                          <span className="haw-plan-gate-step-deps">
                            after step {deps.join(', ')}
                          </span>
                        )}
                      </div>
                    </li>
                  );
                })}
                {remainingCount > 0 && (
                  <li className="haw-plan-gate-more">+{remainingCount} more step{remainingCount === 1 ? '' : 's'}</li>
                )}
              </motion.ol>
            )}
          </AnimatePresence>

          <div className="haw-plan-gate-actions">
            <button
              type="button"
              className="haw-plan-gate-btn haw-plan-gate-ghost haw-plan-gate-reject"
              disabled={busy !== null}
              onClick={() => void handleReject()}
              title="Reject this plan and stop the run"
              aria-label="Reject plan"
            >
              <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.9} color="currentColor" />
            </button>
            <button
              type="button"
              className="haw-plan-gate-btn haw-plan-gate-ghost"
              disabled={busy !== null}
              onClick={onEdit}
            >
              <PhosphorIcon icon={FileEditIcon} size={13} strokeWidth={1.8} color="currentColor" />
              <span>Revise</span>
            </button>
            <button
              type="button"
              className="haw-plan-gate-btn haw-plan-gate-approve"
              disabled={busy !== null}
              onClick={() => void handleApprove()}
            >
              <PhosphorIcon icon={Tick02Icon} size={13} strokeWidth={2.2} color="currentColor" />
              <span>{busy === 'approve' ? 'Starting…' : 'Approve plan'}</span>
            </button>
          </div>
        </motion.section>
      )}
    </AnimatePresence>
  );
}
