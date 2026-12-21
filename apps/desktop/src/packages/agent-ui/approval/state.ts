/**
 * Approval lifecycle vocabulary shared by the tool-approval queue and any
 * surface that reports a gate outcome.
 *
 * The backend gate is blocking: only `pending` holds a tool call open. An
 * approval that was answered is settled, and an unanswered one expires.
 */

export type ApprovalState = 'pending' | 'approved' | 'denied' | 'expired';

const APPROVAL_MAP: Record<string, ApprovalState> = {
  pending: 'pending',
  requested: 'pending',
  waiting: 'pending',
  approved: 'approved',
  allowed: 'approved',
  accepted: 'approved',
  granted: 'approved',
  denied: 'denied',
  rejected: 'denied',
  declined: 'denied',
  expired: 'expired',
  timeout: 'expired',
  abandoned: 'expired',
  // A run that was stopped before the person answered leaves the request
  // unanswered, not denied: it can never approve the tool, and it is no
  // longer blocking.
  cancelled: 'expired',
  canceled: 'expired',
  aborted: 'expired',
  revoked: 'expired',
};

export function normalizeApprovalState(raw: string | null | undefined): ApprovalState {
  if (!raw) return 'pending';
  return APPROVAL_MAP[raw.trim().toLowerCase()] ?? 'pending';
}

export function isApprovalBlocking(state: ApprovalState): boolean {
  return state === 'pending';
}

export function approvalLabel(state: ApprovalState): string {
  switch (state) {
    case 'pending':
      return 'Waiting on approval';
    case 'approved':
      return 'Approved';
    case 'denied':
      return 'Denied';
    case 'expired':
      return 'Expired';
  }
}
