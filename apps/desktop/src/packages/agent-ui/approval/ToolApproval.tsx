import { useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import { useAgentRunStore, type ToolApprovalRequest } from '../../../store/agentRunStore';
import {
  Confirmation,
  ConfirmationAction,
  ConfirmationDescription,
  ConfirmationRequest,
} from '../../../components/ai-elements/confirmation';
import { ItemContent, ItemMedia, ItemTitle } from '../../ui/primitives/item';

/**
 * Tool-approval UI, shared by the main window and the agentic window.
 *
 * Built on the Confirmation pattern: one Item row with the question and a
 * Deny / Approve pair. The previous card buried the decision under a mono
 * label and three equal-weight buttons; the destructive action now reads as
 * the quiet one and approval is the single accent.
 */

/** A malformed or enormous preview must not mount thousands of rows. */
const MAX_DIFF_LINES = 400;

function DiffPreview({ text, pathLabel }: { text: string; pathLabel?: string }) {
  const lines = text.split('\n');
  const hidden = Math.max(0, lines.length - MAX_DIFF_LINES);
  return (
    <div className="haru-approval-diff-card">
      {pathLabel && <div className="haru-approval-diff-head">{pathLabel}</div>}
      <pre className="haru-approval-diff">
        {lines.slice(0, MAX_DIFF_LINES).map((line, i) => (
          <span
            key={i}
            data-kind={
              line.startsWith('+++') || line.startsWith('+')
                ? 'add'
                : line.startsWith('---')
                  ? 'meta'
                  : line.startsWith('-')
                    ? 'remove'
                    : 'context'
            }
          >
            {line || ' '}
          </span>
        ))}
        {hidden > 0 && (
          <span data-kind="meta">{`… ${hidden} more line${hidden === 1 ? '' : 's'} not shown`}</span>
        )}
      </pre>
    </div>
  );
}

export function ApprovalRow({ request }: { request: ToolApprovalRequest }) {
  const respondApproval = useAgentRunStore((s) => s.respondApproval);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const decide = async (approved: boolean, alwaysAllow = false) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await respondApproval(request.approvalId, approved, alwaysAllow);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      // A rejected invoke must not leave the row permanently disabled: the
      // gate is still open, so the person has to be able to answer again.
      setBusy(false);
    }
  };

  // Approval payloads cross the event boundary, so the arguments object is
  // untrusted even though the type says Record.
  const args = request.arguments ?? {};
  const filePath =
    typeof args.path === 'string'
      ? args.path
      : typeof args.target_file === 'string'
        ? args.target_file
        : undefined;

  const argSummary = Object.entries(args)
    .filter(([k]) => k !== 'content' && k !== 'patch' && k !== 'new_content')
    .slice(0, 4)
    .map(([k, v]) => `${k}=${typeof v === 'string' ? v : JSON.stringify(v)}`)
    .join('  ');

  return (
    <div data-testid="tool-approval-row" className="haru-approval-wrap" aria-busy={busy || undefined}>
      <Confirmation state="requested">
        <ItemMedia variant="icon">
          <motion.span
            animate={{ opacity: [0.55, 1, 0.55] }}
            transition={{ duration: 1.8, repeat: Infinity }}
            style={{ display: 'flex' }}
          >
            <PhosphorIcon icon={Alert02Icon} size={15} strokeWidth={1.9} color="currentColor" />
          </motion.span>
        </ItemMedia>

        <ItemContent>
          <div className="haru-approval-title-row">
            <ItemTitle>{request.sentence || `Haru wants to run ${request.tool}`}</ItemTitle>
            <span className="haru-approval-badge">Blocking</span>
          </div>
          <ConfirmationDescription>
            {request.tool} · Waiting on approval
          </ConfirmationDescription>
          {argSummary && !request.preview && (
            <ConfirmationRequest>
              <code className="haru-approval-args" title={argSummary}>
                {argSummary}
              </code>
            </ConfirmationRequest>
          )}
          {request.preview && <DiffPreview text={request.preview} pathLabel={filePath} />}
          {error && (
            <span role="alert" style={{ color: 'var(--error)', fontSize: 'var(--font-xs)' }}>
              Approval was not sent: {error}. Try again.
            </span>
          )}
        </ItemContent>

        <div className="haru-item-actions">
          <ConfirmationAction
            variant="deny"
            disabled={busy}
            onClick={() => void decide(false)}
            title="Reject this call"
          >
            Deny
          </ConfirmationAction>
          <ConfirmationAction
            variant="secondary"
            disabled={busy}
            onClick={() => void decide(true, true)}
            title="Allow this tool and resource for the session"
          >
            Always allow
          </ConfirmationAction>
          <ConfirmationAction disabled={busy} onClick={() => void decide(true)}>
            Approve
          </ConfirmationAction>
        </div>
      </Confirmation>
    </div>
  );
}

/**
 * Every pending approval, as a self-contained block.
 *
 * A window that renders this has a working gate; a window that does not will
 * time out its own tool calls.
 */
export function ToolApprovalQueue({ max = 3, sessionIds }: { max?: number; sessionIds?: ReadonlySet<string> }) {
  const allApprovals = useAgentRunStore((s) => s.approvals);
  const approvals = sessionIds
    ? allApprovals.filter((request) => !request.sessionId || sessionIds.has(request.sessionId))
    : allApprovals;
  if (approvals.length === 0) return null;
  return (
    <AnimatePresence>
      <motion.div
        key="tool-approvals"
        initial={{ opacity: 0, height: 0 }}
        animate={{ opacity: 1, height: 'auto' }}
        exit={{ opacity: 0, height: 0 }}
        transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
        style={{ overflow: 'hidden' }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div role="status" style={{ color: 'var(--text-muted)', fontSize: 'var(--font-xs)' }}>
            {approvals.length} {approvals.length === 1 ? 'action needs' : 'actions need'} approval
          </div>
          {approvals.slice(0, max).map((request) => (
            <ApprovalRow key={request.approvalId} request={request} />
          ))}
        </div>
      </motion.div>
    </AnimatePresence>
  );
}
