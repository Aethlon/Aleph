import { invoke } from '../transport';

/**
 * The one-question check-in after a run. Only a boolean and hashed ids reach
 * telemetry; the question and any conversation text are never sent.
 */
export type RunFeedbackValue = 'yes' | 'no';

export interface RunFeedbackContext {
  project?: string;
  threadId?: string;
  sessionId?: string;
}

export function sendRunFeedback(
  value: RunFeedbackValue,
  context: RunFeedbackContext = {},
): Promise<void> {
  return invoke<void>('telemetry_feedback', {
    value,
    project: context.project ?? null,
    threadId: context.threadId ?? null,
    sessionId: context.sessionId ?? null,
  });
}
