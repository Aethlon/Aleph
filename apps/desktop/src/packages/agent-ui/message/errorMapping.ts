/**
 * One typed, friendly reading of a provider/session failure.
 *
 * The raw provider string is diagnostic evidence, never the message: every
 * class below maps to a short title, one plain sentence and at most two
 * actions. OpenCode Zen free models are the common trap - their free quota
 * belongs to Zen, not to OpenCode Go - so their failure says that directly
 * instead of showing a 429 body.
 *
 * Pure: no store, no DOM, no provider imports. The card, the run lifecycle
 * banner and the model picker's notices all read the same mapping.
 */

export type RunFailureKind =
  | 'free-usage-limit'
  | 'insufficient-balance'
  | 'rate-limit'
  | 'auth'
  | 'model-not-found'
  | 'vision'
  | 'timeout'
  | 'context'
  | 'network'
  | 'internal'
  | 'unknown';

/** What the person can actually do about this failure. */
export type RunFailureAction = 'switch-model' | 'retry' | 'open-settings';

export interface RunFailureInfo {
  kind: RunFailureKind;
  /** Two to four words. */
  title: string;
  /** One plain sentence. Never a stack trace or a provider JSON body. */
  explanation: string;
  primaryAction: RunFailureAction;
  secondaryAction?: RunFailureAction;
  /** The failure points at an OpenCode free-quota model. */
  freeModel?: boolean;
}

const AUTH_RE =
  /401|403|unauthori[sz]ed|invalid.*(api[_ -]?key|token)|authentication|credential/i;
const FREE_USAGE_RE =
  /free\s*usage\s*limit|freeusagelimiterror|free[-\s]?(tier|quota|usage)[^.]*(limit|exhaust|used up)|zen[^.]*free[^.]*(limit|quota|balance)/i;
const BALANCE_RE =
  /\b402\b|insufficient (balance|credits|funds)|no remaining balance|out of (funds|credits)|payment required|empty balance/i;
const RATE_LIMIT_RE =
  /\b429\b|rate.?limit|too many requests|throttl|overload|quota|governor/i;
const MODEL_MISSING_RE =
  /404|model.*(not found|does not exist|unsupported)|unknown model/i;
const TIMEOUT_RE = /timeout|timed out|deadline/i;
const CONTEXT_RE = /context|token limit|too long|maximum context|context window/i;
const NETWORK_RE = /network|dns|connect|refused|unreachable|proxy/i;

/** True for provider/session errors that specifically rejected image input. */
export function isVisionFailure(message: string | null | undefined): boolean {
  return (
    !!message &&
    /image|vision|multimodal/i.test(message) &&
    /support|unsupported|invalid|not allowed|reject/i.test(message)
  );
}

const UNKNOWN: RunFailureInfo = {
  kind: 'unknown',
  title: 'Request failed',
  explanation: 'The provider returned an error. Retry, or check the model and provider settings.',
  primaryAction: 'retry',
  secondaryAction: 'open-settings',
};

/**
 * Classify a failure into title + explanation + actions. Always returns a
 * value: an unrecognised error still gets the honest generic reading.
 */
export function describeRunFailure(message: string | null | undefined): RunFailureInfo {
  const text = (message ?? '').trim();
  if (!text) return UNKNOWN;

  if (AUTH_RE.test(text)) {
    return {
      kind: 'auth',
      title: 'Invalid API key',
      explanation: 'The provider rejected this credential. Check the key in Settings → Providers.',
      primaryAction: 'open-settings',
    };
  }
  if (FREE_USAGE_RE.test(text)) {
    return {
      kind: 'free-usage-limit',
      title: 'Free model unavailable',
      explanation:
        'This free model only works in OpenCode. Switch to a Go model or use your own key.',
      primaryAction: 'switch-model',
      secondaryAction: 'open-settings',
      freeModel: true,
    };
  }
  if (BALANCE_RE.test(text)) {
    return {
      kind: 'insufficient-balance',
      title: 'Insufficient balance',
      explanation:
        'The provider account has no remaining balance. Add credits or switch to another model.',
      primaryAction: 'open-settings',
      secondaryAction: 'switch-model',
    };
  }
  if (RATE_LIMIT_RE.test(text)) {
    return {
      kind: 'rate-limit',
      title: 'Rate limited',
      explanation: 'The provider is rate-limiting this account. Retry shortly or switch models.',
      primaryAction: 'retry',
      secondaryAction: 'switch-model',
    };
  }
  if (isVisionFailure(text)) {
    return {
      kind: 'vision',
      title: 'Image not supported',
      explanation:
        'This model may not accept images. Remove the attachment or switch to a vision-capable model.',
      primaryAction: 'switch-model',
    };
  }
  if (MODEL_MISSING_RE.test(text)) {
    return {
      kind: 'model-not-found',
      title: 'Model not available',
      explanation:
        'That model is not available on this provider. Pick another one in the composer.',
      primaryAction: 'switch-model',
      secondaryAction: 'open-settings',
    };
  }
  if (TIMEOUT_RE.test(text)) {
    return {
      kind: 'timeout',
      title: 'Request timed out',
      explanation: 'The provider stopped responding. Retry, or raise the request timeout.',
      primaryAction: 'retry',
    };
  }
  if (CONTEXT_RE.test(text)) {
    return {
      kind: 'context',
      title: 'Context full',
      explanation:
        'The context window is full. Start a new conversation or compact this thread.',
      primaryAction: 'switch-model',
      secondaryAction: 'retry',
    };
  }
  if (NETWORK_RE.test(text)) {
    return {
      kind: 'network',
      title: 'Connection failed',
      explanation:
        'The request never reached the provider. Check the network, proxy and base URL.',
      primaryAction: 'retry',
      secondaryAction: 'open-settings',
    };
  }
  if (/internal error/i.test(text)) {
    return {
      kind: 'internal',
      title: 'Something went wrong',
      explanation:
        'The agent run hit an internal error. Retry, and copy the details if it repeats.',
      primaryAction: 'retry',
    };
  }
  return UNKNOWN;
}
