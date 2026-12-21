import { describeRunFailure } from '../packages/agent-ui/message/errorMapping';

/**
 * The failure vocabulary shared by the run lifecycle rows and the conversation
 * banner. The typed mapping itself lives beside the error card
 * (`packages/agent-ui/message/errorMapping`) so both surfaces read the same
 * classification; this module keeps the agent-window entry points stable.
 */
export {
  describeRunFailure,
  isVisionFailure,
  type RunFailureAction,
  type RunFailureInfo,
  type RunFailureKind,
} from '../packages/agent-ui/message/errorMapping';

/**
 * Turn a provider/session failure string into the one sentence that tells the
 * user what to do next. The raw message stays on screen underneath - this is a
 * hint, never a replacement - because the exact status and provider text is
 * what makes a support report actionable.
 *
 * `null` means "nothing safe to say": the caller keeps its own generic reason
 * instead of echoing provider text.
 */
export function providerHint(message: string | null | undefined): string | null {
  if (!message) return null;
  const info = describeRunFailure(message);
  if (info.kind === 'unknown' || info.kind === 'internal') return null;
  return info.explanation;
}

/** Providers that will keep failing until configuration changes; retrying the
 *  exact same prompt is pointless, so the banner leads with settings instead. */
export function isConfigFailure(message: string | null | undefined): boolean {
  if (!message) return false;
  return /401|403|unauthori[sz]ed|invalid.*(api[_ -]?key|token)|authentication|credential|404|model.*(not found|does not exist|unsupported)/i.test(
    message,
  );
}
