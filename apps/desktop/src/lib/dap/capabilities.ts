// Which DAP requests the Rust backend actually exposes today, and how the
// client behaves when one is missing.
//
// Verified against `backend/src/lib.rs:2304-2319` (the `generate_handler!`
// list) and `backend/src/dap/mod.rs:465-833` (the command bodies). The backend
// currently exposes exactly:
//
//   dap_get_adapters  dap_launch  dap_disconnect  dap_set_breakpoints
//   dap_continue  dap_pause  dap_step_over  dap_step_in  dap_step_out
//   dap_threads  dap_stack_trace  dap_scopes  dap_variables  dap_evaluate
//   dap_status  dap_list_sessions
//
// Notably ABSENT: anything that wraps `setExpression`, `setVariable`,
// `restart`, `source` or `terminate`. `SessionShared.capabilities`
// (backend/src/dap/session.rs:166) *does* hold the adapter's `initialize`
// capabilities, but no command returns it, so the client cannot even ask
// `supportsRestartRequest` / `supportsSetExpression` before trying.
//
// Consequence for this layer: every optional capability is attempted at most
// once per app run, and a rejection that means "no such Tauri command" is
// turned into a sticky {@link DapUnsupportedError} so the UI can grey the
// affordance out instead of showing a red error forever.
//
// The distinction that matters here is "the command does not exist" versus
// "the backend is not reachable right now". Only the first is cached; the
// second stays an ordinary transient failure, because caching it would disable
// a working feature for the rest of the session.

/** DAP request names the client would like to send. */
export type DapMethod =
  | 'setExpression'
  | 'setVariable'
  | 'restart'
  | 'source'
  | 'terminate';

/** Features the debug UI must be able to switch off cleanly. */
export type DapUnsupportedFeature = 'setExpression' | 'restart';

/**
 * Tauri rejects `invoke('dap_restart')` with a bare string in production
 * (`Command dap_restart not found`) and with an `Error` in the browser shim
 * (`... not found on the invoke registry`). Both spellings are matched; the
 * patterns are deliberately narrow so a genuine adapter error
 * ("Unknown command: restart" would never come from Tauri) cannot poison the
 * cache.
 */
const MISSING_COMMAND_PATTERNS: RegExp[] = [
  /command\s+\S+\s+not found/i,
  /not found on the invoke registry/i,
  /unknown (command|method|invoke)/i,
  /command .* (is )?not (registered|allowed|supported)/i,
  /no such command/i,
  /is not a valid command/i,
];

/** Flatten whatever Tauri rejected with into a comparable string. */
export function dapErrorText(error: unknown): string {
  if (typeof error === 'string') return error;
  if (error instanceof Error) return error.message;
  if (error && typeof error === 'object') {
    const e = error as { message?: unknown; error?: unknown };
    if (typeof e.message === 'string') return e.message;
    if (typeof e.error === 'string') return e.error;
    try {
      return JSON.stringify(error);
    } catch {
      return String(error);
    }
  }
  return String(error);
}

/**
 * True when the rejection means the Tauri command is not registered, i.e. the
 * backend genuinely does not implement this DAP method. A transport failure
 * ("Debugger backend unavailable", `window.__TAURI_INTERNALS__ is undefined`)
 * is NOT this and must stay retryable.
 */
export function isUnsupportedCommandError(error: unknown): boolean {
  const text = dapErrorText(error);
  if (!text) return false;
  return MISSING_COMMAND_PATTERNS.some((p) => p.test(text));
}

/** A DAP method the backend does not expose. Carries enough to explain itself. */
export class DapUnsupportedError extends Error {
  readonly command: string;
  readonly method: DapMethod;

  constructor(command: string, method: DapMethod) {
    super(`This debug adapter build does not support the DAP "${method}" request (${command} is not registered).`);
    this.name = 'DapUnsupportedError';
    this.command = command;
    this.method = method;
  }
}

export function isDapUnsupportedError(error: unknown): error is DapUnsupportedError {
  return error instanceof DapUnsupportedError;
}

// -- Sticky per-process memo ------------------------------------------------

const unsupported = new Set<DapMethod>();

/** Every method found missing so far. Stable within an app run. */
export function unsupportedDapMethods(): DapUnsupportedFeature[] {
  return [...unsupported] as DapUnsupportedFeature[];
}

export function isDapMethodUnsupported(method: DapMethod): boolean {
  return unsupported.has(method);
}

/**
 * Run an optional DAP call. Resolves normally; on "no such command" it marks
 * the method unsupported (once) and rejects with a {@link DapUnsupportedError}
 * so callers can skip the work without re-asking.
 */
export async function withDapFallback<T>(
  method: DapMethod,
  command: string,
  run: () => Promise<T>,
): Promise<T> {
  if (unsupported.has(method)) throw new DapUnsupportedError(command, method);
  try {
    return await run();
  } catch (e) {
    if (isUnsupportedCommandError(e)) {
      unsupported.add(method);
      throw new DapUnsupportedError(command, method);
    }
    throw e;
  }
}

/** Test seam: forget the memo so one run can exercise both branches. */
export function resetDapSupportCache(): void {
  unsupported.clear();
}
