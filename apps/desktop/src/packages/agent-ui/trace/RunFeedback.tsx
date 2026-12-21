import { useCallback, useState } from 'react';
import { sendRunFeedback, type RunFeedbackValue } from '../../../lib/api/telemetry';

/**
 * The periodic check-in after a completed run.
 *
 * It asks one question, offers two words, and disappears once answered. The
 * answer is stored per thread+turn so it does not reappear on reload, and a new
 * run creates a new key so the next check-in is asked again. Nothing from the
 * conversation is included in the telemetry event.
 */
export default function RunFeedback({
  storageKey,
  threadId,
  project,
  sessionId,
}: {
  storageKey: string;
  threadId?: string;
  project?: string;
  sessionId?: string;
}) {
  const [answered, setAnswered] = useState(() => {
    try {
      return localStorage.getItem(storageKey) !== null;
    } catch {
      return false;
    }
  });

  const answer = useCallback(
    (value: RunFeedbackValue) => {
      setAnswered(true);
      try {
        localStorage.setItem(storageKey, value);
      } catch {
        // Private mode or a blocked storage partition: still record the answer.
      }
      void sendRunFeedback(value, { project, threadId, sessionId }).catch(() => {
        // Telemetry must never surface as a chat error.
      });
    },
    [project, sessionId, storageKey, threadId],
  );

  if (answered) return null;

  return (
    <div className="haw-feedback" role="group" aria-label="Run feedback">
      <span className="haw-feedback-question">Did Aleph get the work done?</span>
      <button type="button" onClick={() => answer('yes')}>
        Yes
      </button>
      <button type="button" onClick={() => answer('no')}>
        No
      </button>
    </div>
  );
}
