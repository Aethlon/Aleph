// Debug Console REPL: request construction and result shaping.
//
// The DAP `evaluate` request carries a `context` that is
// `'watch' | 'repl' | 'hover' | 'clipboard'`. Adapters genuinely branch on it:
// debugpy will not complete a bare `a` in `watch` context but will in `repl`,
// and cppdbg refuses `repl` context for a suspended-only expression. Getting
// this field wrong is not a cosmetic bug - the request either fails or returns
// the wrong value - so the context is baked into a single builder here rather
// than passed as a loose string at four call sites.
//
// Backend: `dap_evaluate` (backend/src/dap/mod.rs:765-792) forwards
// `{ expression, frameId, context }` verbatim, defaulting `context` to `repl`
// and `frameId` to the top of the mirrored stack. Both of those defaults are
// wrong for us in one case: while RUNNING there is no frame, and we want an
// explicit `context: 'repl'` on the wire so the adapter never has to guess.

/** The DAP `evaluate` contexts this client sends. */
export type DapEvaluateContext = 'watch' | 'repl' | 'hover' | 'clipboard';

/** Exactly the argv passed to `invoke('dap_evaluate', …)`. */
export interface DapEvaluateRequest {
  sessionId: string;
  expression: string;
  /** null, never undefined: the Rust command takes `Option<i64>`. */
  frameId: number | null;
  context: DapEvaluateContext | null;
}

/** Longest REPL result rendered into the console before it is clipped. */
export const REPL_RESULT_CAP = 4000;

/** `…` marker appended to a clipped REPL result. */
export const REPL_TRUNCATION_MARK = '…';

/**
 * A REPL submission. `context` is ALWAYS the literal string `'repl'` - there is
 * no branch that omits it, because omitting it makes the backend default it
 * and hides the fact from the test suite.
 */
export function buildReplRequest(
  sessionId: string,
  expression: string,
  frameId: number | null | undefined,
): DapEvaluateRequest {
  return {
    sessionId,
    expression,
    frameId: typeof frameId === 'number' && Number.isFinite(frameId) ? frameId : null,
    context: 'repl',
  };
}

/** A watch evaluation. Same wire shape, different context. */
export function buildWatchRequest(
  sessionId: string,
  expression: string,
  frameId: number | null | undefined,
): DapEvaluateRequest {
  return {
    sessionId,
    expression,
    frameId: typeof frameId === 'number' && Number.isFinite(frameId) ? frameId : null,
    context: 'watch',
  };
}

/** A `setExpression` argv. `dap_set_expression` does not exist yet - see
 *  `lib/dap/capabilities.ts`; the shape is fixed here so wiring the backend
 *  command up later is a one-line change. */
export interface DapSetExpressionRequest {
  sessionId: string;
  expression: string;
  value: string;
  frameId: number | null;
  context: DapEvaluateContext;
}

export function buildSetExpressionRequest(
  sessionId: string,
  expression: string,
  value: string,
  frameId: number | null | undefined,
  context: DapEvaluateContext = 'watch',
): DapSetExpressionRequest {
  return {
    sessionId,
    expression,
    value,
    frameId: typeof frameId === 'number' && Number.isFinite(frameId) ? frameId : null,
    context,
  };
}

/** What a clipped result looks like, and what it cost. */
export interface TruncatedText {
  text: string;
  truncated: boolean;
  /** Characters in the ORIGINAL string, before clipping. */
  originalLength: number;
  /** How many characters were dropped. 0 when nothing was. */
  dropped: number;
}

/**
 * Clip a result to `cap`, appending the truncation mark. Counts are
 * code-unit based (what `String.length` reports) - splitting a surrogate pair
 * would put a lone half in the console, and a REPL value is never long enough
 * for that to matter.
 *
 * A result that is already exactly `cap` long is NOT marked truncated: the
 * mark would be the only thing that pushed it over, and claiming truncation
 * for an intact value is worse than a one-character overflow.
 */
export function truncateReplResult(text: string, cap: number = REPL_RESULT_CAP): TruncatedText {
  const original = text ?? '';
  if (cap < 0) {
    return { text: original, truncated: false, originalLength: original.length, dropped: 0 };
  }
  if (original.length <= cap) {
    return { text: original, truncated: false, originalLength: original.length, dropped: 0 };
  }
  const head = original.slice(0, cap);
  return {
    text: `${head}${REPL_TRUNCATION_MARK}`,
    truncated: true,
    originalLength: original.length,
    dropped: original.length - cap,
  };
}

/** The console line for a REPL result: `value`, or `value (type)`. */
export function formatReplResult(
  result: string,
  type?: string | null,
  cap: number = REPL_RESULT_CAP,
): string {
  const { text } = truncateReplResult(result ?? '', cap);
  return type ? `${text} (${type})` : text;
}

/**
 * True when this rejection is the adapter saying "I will not evaluate that"
 * rather than the transport being down. Adapters phrase it many ways; the
 * shared prefix is the request word itself.
 */
export function isEvaluationRejection(message: string): boolean {
  return /^(?:cannot|could not|unable to|can't|failed to|unsupported|not supported|invalid)\b/i.test(
    (message ?? '').trim(),
  );
}
