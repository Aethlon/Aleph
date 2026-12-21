/**
 * The backend's *recorded* failures, as one list every LSP surface can render.
 *
 * `lsp_list_servers` carries a real, human-readable reason per **language**
 * (`last_error` / `last_error_at`, joined against the registry in
 * `backend/src/lsp/registry.rs`). It is the only channel that survives a server
 * being evicted and it is keyed on the language rather than on a file extension,
 * which makes it the one answer that also covers a language nobody has ever
 * opened a file of.
 *
 * That last part is the whole reason this module exists. `lspStore.serverStatuses`
 * is keyed on **extension** and only gains an entry when this session attempted a
 * start for it, so before this the footer chip and the `view:lsp-errors` window
 * had nothing at all to say about a server that failed to install or failed to
 * start before a file was opened — Settings was the only surface that knew, and
 * Settings is where you go *after* the footer has told you nothing. The window
 * opened to "No language server has reported a problem", which reads as "nothing
 * is wrong" when the truth was "something is very wrong and you are being told
 * about it in the wrong place".
 *
 * So the rule the three surfaces now share: a language is a problem when the
 * backend has a reason on record for it and no server is running for it right
 * now. This module turns that rule into data, once, so the footer, the error
 * window and Settings cannot disagree about it.
 *
 * Pure on purpose — it takes the two lists as parameters and asks nothing of the
 * store, the client or Tauri — so the rule above is asserted without a window.
 */

import { lastFailureFor } from './lspStore';
import { failureHeadline, type LspIndicator } from './statusModel';
import type { LspServerInfo } from '../api/lspAdmin';
import type { LspInstallState } from './autoInstall';
import type { LspServerStatus } from './lspStore';

/**
 * Where a recorded failure came from.
 *
 * `install` is the one the backend cannot answer: `lsp_install_server` and
 * `lsp_install_private` never touch `LAST_FAILURES`, so an install failure is only
 * known from this process's own install lifecycle. The other two are what the
 * backend records, and they are told apart by the store's own lifecycle rather
 * than by reading its prose — with one honest fallback for a failure recorded
 * before this window had any evidence of its own.
 */
export type LspFailureOrigin = 'start' | 'crash' | 'install';

/** The word a row shows for each origin. Lower case, per the style guide. */
export const LSP_FAILURE_ORIGIN_LABEL: Record<LspFailureOrigin, string> = {
  start: 'start',
  crash: 'crash',
  install: 'install',
};

/** One language's last recorded failure, resolved into something a row can print. */
export interface LspRecordedFailure {
  languageId: string;
  /**
   * The binary name, taken from the backend's own row (`command`) — that is the
   * command HARU spawns and therefore the thing the user would type. Falls back
   * to the language id, which is better than an empty cell.
   */
  serverName: string;
  /** The backend's sentence, verbatim, line breaks included. Never rewritten. */
  message: string;
  /** Unix epoch ms, or null when the backend reported no time for it. */
  at: number | null;
  origin: LspFailureOrigin;
  /** Every extension the language's server serves, from the backend's row. */
  extensions: readonly string[];
  /**
   * The extension `startServer` can be addressed by, or `''`.
   *
   * `''` is the honest "there is nothing here to restart": a recorded failure
   * with no extension has no address to start a server *at*, so a restart button
   * for it would be a button that cannot do anything.
   */
  restartExtension: string;
  /**
   * Whether this session has a `serverStatuses` entry for the language.
   *
   * The distinction the error window turns on: an entry means the live surfaces
   * (footer chip, log view) already have something to show for this language, and
   * `false` means this failure is one they structurally cannot see.
   */
  hasStatus: boolean;
}

/**
 * The backend's own crash sentence, as a shape rather than a story.
 *
 * `crash_message` in `backend/src/lsp/mod.rs` is the only writer that can produce
 * a failure for a server that *had* answered `initialize`, and every one of its
 * four branches ends with "after starting". Matching on that is deliberately not
 * parsing prose — it is recognising the one marker that distinguishes "the spawn
 * or the handshake failed" from "the process died under a live server", on a
 * record that outlived the event and so left no other evidence behind.
 */
const CRASH_AFTER_STARTING = /after starting/i;

/** A failure the store itself recorded, when there is one, for this language. */
function statusFor(
  statuses: Iterable<LspServerStatus>,
  languageId: string,
): LspServerStatus | null {
  for (const status of statuses) {
    if ((status.languageId || status.extension) === languageId) return status;
  }
  return null;
}

/**
 * Install beats crash beats start.
 *
 * An install failure explains *why* the start failed (the binary was never
 * fetched), so it is the most useful thing to say; a crash says the server ran and
 * died; anything else is the spawn or the handshake, which is what the backend
 * records for a start.
 */
export function originForFailure(
  message: string,
  status: LspServerStatus | null,
  installPhase: LspInstallState['phase'] | undefined,
): LspFailureOrigin {
  if (installPhase === 'Failed') return 'install';
  if (status?.failureOrigin) return status.failureOrigin;
  if (CRASH_AFTER_STARTING.test(message)) return 'crash';
  return 'start';
}

/**
 * Every language the backend has a failure on record for, one row per language.
 *
 * Two languages are deliberately *not* in the result:
 *
 *  * one whose server is running now — `last_error` is a *last* failure, and the
 *    backend clears it only when a start succeeds, so a server that recovered from
 *    a crash can still carry the crash. Reporting it would put a live server in
 *    the same red state as one that has never worked (the rule Settings already
 *    follows, and the one its tests pin);
 *  * one with nothing on record — `lastFailureFor` answers null for that, which is
 *    the healthy case.
 *
 * Order is the backend's own row order, so a surface rendering the list cannot
 * shuffle it by deciding to render it differently.
 */
export function recordedFailures(
  rows: Iterable<LspServerInfo>,
  statuses: Iterable<LspServerStatus> = [],
  installs: ReadonlyMap<string, LspInstallState> = new Map(),
): LspRecordedFailure[] {
  const live = [...statuses];
  const list = [...rows];
  const seen = new Set<string>();
  const out: LspRecordedFailure[] = [];

  for (const row of list) {
    const languageId = row.language_id;
    // Two configs can serve one language (`.yaml` and `.yml` under separate
    // names), and the recorded failure is keyed on the language — so the second
    // row of a language is not a second failure.
    if (!languageId || seen.has(languageId)) continue;
    const failure = lastFailureFor(list, languageId);
    if (!failure) continue;
    seen.add(languageId);

    const status = statusFor(live, languageId);
    if (row.running === true || status?.running) continue;

    const extensions = row.file_extensions.filter((ext) => typeof ext === 'string' && ext.length > 0);
    out.push({
      languageId,
      serverName: row.command || languageId,
      message: failure.message,
      at: failure.at,
      origin: originForFailure(failure.message, status, installs.get(languageId)?.phase),
      extensions,
      restartExtension: extensions[0] ?? '',
      hasStatus: status !== null,
    });
  }

  return out;
}

/**
 * The failures the live surfaces structurally cannot show.
 *
 * A language with a `serverStatuses` entry is already in the footer chip and in
 * the log view, and printing it a second time here would give one failure two
 * rows — the duplication `oneStatusPerLanguage` exists to prevent.
 */
export function failuresWithoutStatus(failures: readonly LspRecordedFailure[]): LspRecordedFailure[] {
  return failures.filter((failure) => !failure.hasStatus);
}

/** One language's failure out of a list, or null. */
export function recordedFailureFor(
  failures: readonly LspRecordedFailure[],
  languageId: string,
): LspRecordedFailure | null {
  return failures.find((failure) => failure.languageId === languageId) ?? null;
}

/**
 * The strip's content for failures the live statuses cannot show, or `null`.
 *
 * This is the half of the footer that did not exist before. A language with a
 * recorded failure and no `serverStatuses` entry produced no indicator at all, so
 * the strip either stayed silent or said something generic about a *different*
 * language — and the window it opened was empty, because the window derived from
 * the same map.
 *
 * Two rules it must not lose:
 *  * `null` for no failures, so "nothing recorded" still renders no element. The
 *    rule the indicator was written for — absence is expressed as absence —
 *    applies to this channel too, and a chip that appears because the backend
 *    happened to still have a stale record is exactly the permanently grey circle
 *    this module was written to end.
 *  * a real failure outranks a download in flight in another language. That is
 *    the existing precedence in `indicatorFor` (Zed's, `activity_indicator.rs:583`):
 *    a failure is a failure whether or not something else is still working.
 */
export function indicatorForFailures(
  failures: readonly LspRecordedFailure[],
): LspIndicator | null {
  if (failures.length === 0) return null;
  const names = [...new Set(failures.map((f) => f.serverName || f.languageId).filter(Boolean))];
  const first = failures[0];
  const reason = failureHeadline(first.message);
  return {
    tone: 'error',
    label: `LSP ${names.length}`,
    message:
      failures.length === 1
        ? `${first.serverName || first.languageId}: ${reason}. Click to show error.`
        : `Failed to run ${join(names)}. ${reason} Click to show error.`,
    actionable: true,
    extensions: [...new Set(failures.map((f) => f.languageId))],
    languages: names,
  };
}

/** `a, b and c` — the form a sentence actually wants. Mirrors statusModel's. */
function join(names: readonly string[]): string {
  if (names.length === 0) return 'the language server';
  if (names.length === 1) return names[0];
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}

/**
 * The file extension a name belongs to, lowercase and without the dot.
 *
 * Duplicated from `lib/editor/monacoSetup` on purpose: this module is imported by
 * pure model code and by tests that assert the rule, and the editor bootstrap
 * pulls monaco and its workers in with it. Three lines of regex are cheaper than
 * that coupling.
 */
export function fileExtension(nameOrPath: string): string {
  const base = nameOrPath.split(/[\\/]/).pop() ?? nameOrPath;
  const m = /\.([A-Za-z0-9]+)$/.exec(base);
  return m ? m[1].toLowerCase() : '';
}

/**
 * When the failure happened, in words a row can print.
 *
 * Absolute *and* relative on purpose: "3 days ago" alone cannot be compared with
 * a log line the user is holding, and a timestamp alone makes a stale record look
 * like a fresh one. `now` is a parameter so the wording is assertable.
 */
export function failureTimeLabel(at: number | null, now: number = Date.now()): string {
  if (at === null || !Number.isFinite(at) || at <= 0) return 'time unknown';
  const stamp = new Date(at);
  if (Number.isNaN(stamp.getTime())) return 'time unknown';
  const seconds = Math.max(0, Math.round((now - at) / 1000));
  const ago =
    seconds < 60 ? 'just now'
      : seconds < 3600 ? `${Math.round(seconds / 60)} min ago`
        : seconds < 86400 ? `${Math.round(seconds / 3600)} h ago`
          : `${Math.round(seconds / 86400)} d ago`;
  return `${stamp.toLocaleString()} (${ago})`;
}