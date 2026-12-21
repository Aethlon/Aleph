import { useEffect, useRef, useState } from 'react';
import AgentBot from '../../../components/agentic/AgentBot';
import { useCountdownSeconds } from './useCountdown';

const recoveryLabels = {
  provider: 'Retrying the model request',
  waiting: 'Waiting for the model',
  streaming: 'Receiving the model response',
  stall: 'The provider stopped sending data; retrying',
  context: 'Reducing context for the next attempt',
  checking: 'Checking changes',
  repair: 'Fixing failed checks',
  goal: 'Checking the thread goal',
  loop: 'Trying a different approach',
};

export interface RunRecovery {
  sessionId: string;
  kind: keyof typeof recoveryLabels;
  attempt?: number;
  maxAttempts?: number;
  waitUntil?: number;
}

export function readRunRecovery(payload: Record<string, unknown>): RunRecovery | null {
  const { session_id, kind, attempt, max_attempts, timestamp, wait_seconds } = payload;
  if (typeof session_id !== 'string' || typeof kind !== 'string' ||
      !Object.prototype.hasOwnProperty.call(recoveryLabels, kind)) {
    return null;
  }
  return {
    sessionId: session_id,
    kind: kind as RunRecovery['kind'],
    attempt: typeof attempt === 'number' ? attempt : undefined,
    maxAttempts: typeof max_attempts === 'number' ? max_attempts : undefined,
    waitUntil: typeof wait_seconds === 'number' && typeof timestamp === 'number'
      ? timestamp + wait_seconds * 1000
      : undefined,
  };
}

function attemptLabel(recovery: RunRecovery): string {
  if (recovery.attempt === undefined) return '';
  return `attempt ${recovery.attempt}${recovery.maxAttempts ? ` of ${recovery.maxAttempts}` : ''}`;
}

/**
 * The visible run status line. The countdown is appended only when the event
 * carried a real deadline (`waitUntil`); without one the line keeps its plain
 * text instead of pretending to know when the next attempt lands.
 */
export function recoveryLine(recovery: RunRecovery | null, seconds: number | null): string {
  if (!recovery) return 'Working';
  const bits = [recoveryLabels[recovery.kind]];
  const attempt = attemptLabel(recovery);
  if (attempt) bits.push(attempt);
  if (seconds !== null) bits.push(seconds <= 0 ? 'Retrying now' : `next in ${seconds}s`);
  return bits.join(' · ');
}

/**
 * Compact countdown used beside a status pill. It has no live region of its
 * own: the announcements belong to the status line so a tick never interrupts
 * a screen reader.
 */
export function RecoveryCountdown({ recovery }: { recovery: RunRecovery | null }) {
  const seconds = useCountdownSeconds(recovery?.waitUntil);
  if (!recovery || seconds === null) return null;
  return (
    <span
      className="haw-run-status-wait"
      aria-hidden="true"
      style={{
        color: 'var(--text-faint)',
        fontSize: 'var(--font-2xs)',
        fontVariantNumeric: 'tabular-nums',
        whiteSpace: 'nowrap',
      }}
    >
      {seconds <= 0 ? 'Retrying now' : `next in ${seconds}s`}
    </span>
  );
}

export default function RunStatus({
  recovery,
  stalled,
  onStop,
}: {
  recovery: RunRecovery | null;
  stalled: boolean;
  onStop: () => void;
}) {
  const seconds = useCountdownSeconds(recovery?.waitUntil);
  const softPhase = recovery?.kind === 'waiting' || recovery?.kind === 'streaming';
  // A stall means "no update in a while", not a failure: the run may still be
  // working, so the face must not paint the failure state.
  const botState = stalled ? 'blocked' : recovery && !softPhase ? 'blocked' : 'working';
  const attemptKey = `${recovery?.sessionId ?? ''}:${recovery?.kind ?? ''}:${recovery?.attempt ?? ''}`;
  const announcedAttempt = useRef('');
  const announcedZero = useRef(false);
  const [announcement, setAnnouncement] = useState('');

  // Announce the attempt change once, not the ticking seconds.
  useEffect(() => {
    if (!recovery) {
      announcedAttempt.current = '';
      announcedZero.current = false;
      setAnnouncement('');
      return;
    }
    if (announcedAttempt.current === attemptKey) return;
    announcedAttempt.current = attemptKey;
    announcedZero.current = false;
    const attempt = attemptLabel(recovery);
    setAnnouncement(`${recoveryLabels[recovery.kind]}${attempt ? `, ${attempt}` : ''}`);
  }, [attemptKey, recovery]);

  // Announce the zero transition once per attempt.
  useEffect(() => {
    if (seconds === null) {
      announcedZero.current = false;
      return;
    }
    if (seconds > 0 || announcedZero.current) return;
    announcedZero.current = true;
    setAnnouncement('Retrying now');
  }, [seconds]);

  return (
    <div className="haw-run-status" data-stalled={stalled || undefined}>
      <div className="haw-run-status-message" role="status">
        <span aria-hidden="true">
          <AgentBot state={botState} size="sm" />
        </span>
        <span>{stalled ? 'No update in a while' : recoveryLine(recovery, seconds)}</span>
        <span className="haru-sr-only" aria-live="polite">
          {announcement}
        </span>
      </div>
      <button type="button" className="haw-mini-btn" onClick={onStop}>Stop run</button>
    </div>
  );
}
