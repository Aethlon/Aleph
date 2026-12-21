import { create } from 'zustand';
import { getLspClient } from './lspClient';
import { lspPolicyTarget } from './autoInstallPolicy';
import { getLanguageRegistry } from './languages';
import {
  loadLanguageSupport,
  prerequisiteProbes,
  refreshPrerequisiteProbes,
  resetPrerequisiteProbes,
  satisfiedPrerequisites,
  supportForLanguage,
  type PrerequisiteProbe,
} from './support';
import { toolchainNotificationFor, toolchainNotificationLatch, explainMissingServer, hasSomethingToSay } from './missing';
import {
  autoInstallLatch,
  beginInstallRequest,
  classifyInstallFailure,
  classifyServerKind,
  createFailureLatch,
  decideTrigger,
  describeInstallFailure,
  installLatchKey,
  isInstallInFlight,
  languagesForInstallEvent,
  markNotInstalled,
  npmSourceFor,
  reduceDownloadStatus,
  stageToPhase,
  toolchainGateNotification,
  wirePhaseToPhase,
  type LspDownloadStatusEvent,
  type LspInstallPhase,
  type LspInstallState,
  type LspNpmIndex,
  type TriggerDecision,
} from './autoInstall';
import { fetchManagedCatalog, fetchPrivateNpmIndex, resolveLspBinary, subscribeLspDownloadStatus } from './installRuntime';
import type { LspFailureOrigin } from './failures';
import {
  lspInstallPrivate,
  listLspServers,
  subscribeLspInstallProgress,
  type LspInstallProgress,
  type LspServerInfo,
} from '../api/lspAdmin';
import { lspAutoInstallFor, useLspSettings, useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';

// Per-message tracing is hundreds of lines per second against a tsserver
// session, so it is dev-only.
const LSP_DEBUG = import.meta.env.DEV;

export interface LspDiagnosticRelatedInformation {
  location: {
    uri: string;
    range: { start: { line: number; character: number }; end: { line: number; character: number } };
  };
  message: string;
}

export interface LspDiagnostic {
  range: {
    start: { line: number; character: number };
    end: { line: number; character: number };
  };
  severity?: number;
  message: string;
  source?: string;
  code?: string | number;
  /** LSP DiagnosticTag: 1 = Unnecessary, 2 = Deprecated. */
  tags?: number[];
  relatedInformation?: LspDiagnosticRelatedInformation[];
  /** Present when the server published a `codeDescription.href` for `code`. */
  codeDescription?: { href: string };
  /** Opaque server state, echoed back in codeAction requests. */
  data?: unknown;
}

/** LSP DiagnosticTag values (LSP 3.17 §Diagnostic). */
export const DIAGNOSTIC_TAG_UNNECESSARY = 1;
export const DIAGNOSTIC_TAG_DEPRECATED = 2;

/**
 * Enrich one diagnostic for display without losing the original payload.
 *
 * `code`, the tags and `relatedInformation` have no rendering of their own in
 * the Problems panel and monaco's marker hover, so they are folded into the
 * message: `[2304]`, `(deprecated)`, `? other.ts:12`. Everything else - the
 * range, `data`, `codeDescription` — is passed through untouched, because those
 * are sent back verbatim in `textDocument/codeAction` and servers match on them.
 */
export function normalizeDiagnostic(raw: unknown): LspDiagnostic {
  const d = (raw && typeof raw === 'object' ? raw : {}) as LspDiagnostic;
  const tags = Array.isArray(d.tags) ? d.tags.filter((t) => typeof t === 'number') : [];
  const related = Array.isArray(d.relatedInformation) ? d.relatedInformation : [];
  const message = typeof d.message === 'string' ? d.message : '';
  const codeLabel =
    d.code === undefined || d.code === null || d.code === ''
      ? ''
      : ` [${typeof d.code === 'number' ? d.code : String(d.code)}]`;

  const tagLabel = tags.includes(DIAGNOSTIC_TAG_UNNECESSARY)
    ? ' (unnecessary)'
    : tags.includes(DIAGNOSTIC_TAG_DEPRECATED)
      ? ' (deprecated)'
      : '';
  const relatedLabel = related
    .slice(0, 2)
    .map((r) => {
      const uri = r?.location?.uri;
      const line = r?.location?.range?.start?.line;
      if (typeof uri !== 'string' || typeof line !== 'number') return '';
      const name = uri.split(/[\\/]/).pop() || uri;
      return ` ? ${name}:${line + 1}`;
    })
    .filter(Boolean)
    .join('');

  const decorated = `${message}${tagLabel}${relatedLabel}${codeLabel}`;
  if (decorated === message) return d;

  // An "unnecessary"/"deprecated" note is about the code, not a problem with it,
  // and servers send it without a severity - default that to Hint so it does
  // not read as an error.
  const severity =
    d.severity === undefined && (tags.includes(DIAGNOSTIC_TAG_UNNECESSARY) || tags.includes(DIAGNOSTIC_TAG_DEPRECATED))
      ? 4
      : d.severity;

  return { ...d, severity, message: decorated };
}

export function normalizeDiagnostics(raw: unknown): LspDiagnostic[] {
  if (!Array.isArray(raw)) return [];
  return raw.map(normalizeDiagnostic);
}

/** First extension mapped to `serverId` — a server is shared by sibling
 *  extensions (.ts/.tsx), and any of them identifies it well enough. */
function extForServerId(statuses: Map<string, LspServerStatus>, serverId: string): string {
  for (const [ext, st] of statuses) {
    if (st.serverId === serverId) return ext;
  }
  return '';
}

/** Language id for `ext`, resolved through the registry's own lookup so the
 *  status surface can name the language rather than the file extension. */
function getLanguageIdFor(ext: string): string {
  try {
    return getLanguageRegistry().getConfigForExtension(ext)?.language_id ?? ext;
  } catch {
    return ext;
  }
}

/** A Tauri rejection arrives as a bare string often enough that assuming an
 *  `Error` loses the message - which here would lose the only reason there is. */
function errorText(e: unknown): string {
  if (typeof e === 'string' && e.trim()) return e.trim();
  if (e instanceof Error && e.message.trim()) return e.message.trim();
  if (e && typeof e === 'object') {
    const rec = e as Record<string, unknown>;
    if (typeof rec.message === 'string' && rec.message.trim()) return rec.message.trim();
  }
  return String(e);
}

/** Cap on the retained stderr tail per server. */
const LOG_TAIL_LINES = 40;

/**
 * Append one stderr line to every extension that server serves.
 *
 * Keyed off `serverId` because a shared server (.ts and .tsx are one process)
 * writes to the same stderr, and the status entry that matters is whichever
 * extension the user is looking at.
 */
function appendServerLog(
  set: (fn: (s: LspStore) => Partial<LspStore>) => void,
  get: () => LspStore,
  serverId: string,
  message: string,
): void {
  if (!serverId || typeof message !== 'string' || !message.trim()) return;
  const statuses = get().serverStatuses;
  const targets = [...statuses.entries()].filter(([, st]) => st.serverId === serverId);
  if (targets.length === 0) return;
  set(() => {
    const next = new Map(statuses);
    for (const [ext, st] of targets) {
      const log = [...(st.log ?? []), message];
      next.set(ext, {
        ...st,
        log: log.length > LOG_TAIL_LINES ? log.slice(log.length - LOG_TAIL_LINES) : log,
      });
    }
    return { serverStatuses: next };
  });
}

export interface LspServerStatus {
  serverId: string;
  languageId: string;
  /**
   * The key this store holds the entry under, and the reason one language can
   * have several entries: `.yaml` and `.yml` are one process but two addresses.
   *
   * Deliberate — `stopServer(ext)`, `appendServerLog` and `publishInstall` all
   * address a server by the extension of the file it serves. The consequence is
   * that **this map is not a server list**: a language with N extensions is N
   * entries, and a surface that renders a row per entry renders the same server
   * N times under the same header (which prints `languageId`). Anything turning
   * this into a per-server list must collapse it first, with
   * `oneStatusPerLanguage` from `./statusModel`.
   */
  extension: string;
  running: boolean;
  /** 'restarting' = crashed, auto-restart backoff in progress (see lspClient). */
  status: 'starting' | 'running' | 'restarting' | 'error' | 'stopped';
  /**
   * Why a start failed, verbatim from the rejection. Null otherwise.
   *
   * Not optional in spirit: `'error'` with no reason is the state this field
   * exists to prevent, because a failed server that cannot say why is exactly
   * as useless as a missing one that cannot say what to install.
   */
  error?: string | null;
  /** Bounded stderr tail from the server, newest last. */
  log?: string[];
  /**
   * The managed install lifecycle for this language, when one is in play.
   *
   * Held here rather than in a parallel map because this is the object every
   * surface already reads: the footer chip, the status strip and the log view
   * all take `serverStatuses`, so a download becomes visible through the
   * existing pipeline instead of needing each of them to subscribe again.
   */
  install?: LspInstallState | null;
  /**
   * Which lifecycle wrote `error`, so the failure window can say where the
   * failure came from without parsing the sentence.
   *
   * Set on every path that writes a real reason: `onStartFailed` and a rejected
   * `startServer` say `start`, the restart machine spending its budget says
   * `crash`, and an install that died is stamped `install` by
   * `publishInstall`'s mirror. Null on an entry that has never failed.
   *
   * Optional because the value only exists to *add* a word next to a reason that
   * is already whole — a reason read without it must still say everything.
   */
  failureOrigin?: LspFailureOrigin | null;
}

/**
 * The backend's record of why a language's server last failed.
 *
 * A *different* channel from {@link LspServerStatus.error}, and deliberately so.
 * That field is this process telling itself why the `lsp_start` it issued
 * rejected; it only exists for starts this session attempted, and it says nothing
 * about a server that was already dead when the app opened. `last_error` is the
 * manager's own bookkeeping, keyed on the language rather than on a file
 * extension, and it outlives the server entry — which is why it is the answer for
 * the Settings list, where a user goes to ask why a server is not working.
 *
 * The join from those two fields to something a surface can render, and the three
 * surfaces that render it, live in `./failures`; this stays here because it is the
 * read of the wire shape and it predates them.
 */
export interface LspLastFailure {
  /** Verbatim from the failure path. Never summarised or rewritten here. */
  message: string;
  /** Unix epoch ms, or null when the backend reported no time for it. */
  at: number | null;
}

/**
 * One language's last recorded failure, out of an `lsp_list_servers` payload.
 *
 * `null` for a language with nothing on record — the healthy case, and one that
 * must stay distinguishable from a row missing the field entirely. Both are
 * treated as "no failure": the backend always sends the key, and a payload from
 * an older build is not a server in trouble.
 */
export function lastFailureFor(
  rows: Iterable<LspServerInfo>,
  languageId: string,
): LspLastFailure | null {
  for (const row of rows) {
    if (row.language_id !== languageId) continue;
    const message = typeof row.last_error === 'string' ? row.last_error.trim() : '';
    if (!message) return null;
    return { message, at: typeof row.last_error_at === 'number' ? row.last_error_at : null };
  }
  return null;
}

// -- The shared server list ----------------------------------------------------
//
// `lsp_list_servers` is the only command that answers for a language this session
// never tried to start, and it is the only one whose answer outlives the server
// entry: its `last_error` is keyed on the language and is written by
// `record_start_failure` on the Rust side (`backend/src/lsp/mod.rs`).
//
// It used to be called from exactly one place — Settings, which kept the rows in
// local `useState` — so the footer chip and the `view:lsp-errors` window had no
// access to the only record that explains a failure nobody has seen a start for.
// Hence: one list in the store, read at init and refreshed whenever a failure is
// recorded, and every surface derives from it.

/**
 * The in-flight read, so a burst of failures is one request.
 *
 * Five languages failing during an index run, or one language failing on each of
 * a dozen files, would otherwise be a dozen `lsp_list_servers` round trips
 * racing to write the same answer.
 */
let serversRead: Promise<void> | null = null;

async function readServers(): Promise<void> {
  try {
    const rows = await listLspServers();
    // A `null` payload is a backend without the command, and it must not become
    // `servers: null` for every reader. An empty list on a working backend is a
    // real answer (no servers registered) and is kept as one.
    const list = Array.isArray(rows) ? rows : [];
    useLspStore.setState({ servers: list, serversLoaded: true, serversError: null });
  } catch (e) {
    // Deliberately does not clear `servers`: a refresh that raced a start must
    // not blank a list that was working a moment ago. The reason is recorded so
    // Settings can say the list is untrustworthy rather than empty.
    useLspStore.setState({ serversLoaded: true, serversError: errorText(e) });
  }
}

/** The store action: read the list, or join the read already running. */
export function refreshServers(): Promise<void> {
  if (serversRead) return serversRead;
  serversRead = readServers().finally(() => {
    serversRead = null;
  });
  return serversRead;
}

// -- Auto-install orchestration -----------------------------------------------
//
// The pure decision lives in `autoInstall.ts`; this is the part that talks to
// the backend and writes the result somewhere a surface can see it.
//
// Three rules shape it:
//  * it runs on *detection* — a start was asked for and no server is running —
//    which is the same moment for the project prewarm and for a file being
//    opened, because both go through `LspClient.startServer`;
//  * it never blocks the start. `lsp_resolve_binary` does not block, and
//    neither does this, so a slow download cannot delay a file opening;
//  * it is *once per language per process*, and a deliberate retry re-arms it.

/** Guards against the two callers of the trigger racing each other. */
const installInFlight = new Set<string>();

/** One failure toast per language, so a retry burst cannot become a barrage. */
const installFailureLatch = createFailureLatch();

/**
 * The one-click progress subscription's teardown, so a project switch stops
 * folding install events into the next project's state.
 */
let unlistenInstallProgress: (() => void) | null = null;

/**
 * The managed-download subscription's teardown.
 *
 * `subscribeLspDownloadStatus` is async (it awaits `listen`), so the unlisten
 * arrives after `init` returned - which is exactly why a plain local could not
 * hold it, and why before this it was never stored at all: every re-init added
 * another listener that folded each phase in twice. A set, because a re-init
 * without a teardown (tests) must not cancel its own fresh listener through the
 * previous one's unlisten: only `destroy` closes them.
 */
const downloadStatusUnlistens = new Set<() => void>();
/** Bumped by each init/destroy pair, so a `listen` that resolves late closes. */
let downloadStatusEpoch = 0;

/**
 * The key the automatic-install latch is spent against for `languageId`.
 *
 * The npm package when HARU has a private recipe for the language, the language
 * id otherwise, so five languages served by one package spend one attempt
 * between them instead of requesting the same download five times.
 */
function latchKeyFor(languageId: string): string {
  return installLatchKey(useLspStore.getState().privateNpm, languageId);
}

/**
 * Forget both latches.
 *
 * Called by `destroy()` so a project switch cannot inherit the previous
 * project's failed attempts, and by tests so one case cannot leave the next one
 * believing its toast was already shown — a module-level latch with no reset is
 * precisely the shape of the reference implementation's bug.
 */
export function resetAutoInstallLatches(): void {
  autoInstallLatch.reset();
  installFailureLatch.reset();
}

function currentProjectPath(): string {
  try {
    // The policy path, not the checkout: an ephemeral worktree project has
    // `path = checkout` and `policyRoot = base project`.
    return lspPolicyTarget(useHaruStore.getState().currentProject).policyPath;
  } catch {
    return '';
  }
}

/**
 * Push the resolved automatic-install setting into the LSP client.
 *
 * The backend remembers it for start paths that have no per-call argument
 * (`check_diagnostics`, `lsp_sync_file`); the client also sends it on every
 * `lsp_start`. Called at init, on every settings change, before every store
 * start, and by the project-open hook when the project (and therefore any
 * per-project override) changes.
 */
export function applyLspAutoInstallPolicy(): void {
  const client = getLspClient();
  // A test double (or an older client) may not carry the setter; the per-start
  // argument still works there.
  if (typeof client.setAutoInstallAllowed !== 'function') return;
  let project: { path: string; policyRoot?: string } | null = null;
  try {
    project = useHaruStore.getState().currentProject;
  } catch {
    // Standalone store during teardown: fall back to the process default.
  }
  const target = lspPolicyTarget(project);
  client.setAutoInstallAllowed(
    lspAutoInstallFor(useLspSettings.getState(), target.policyPath),
    target.registerRoot,
  );
}

/** Kept so a re-init does not stack a second settings subscription. */
let unsubscribeLspSettings: (() => void) | null = null;

/** Extensions the store knows for one language (.ts and .tsx share a server). */
function extsForLanguage(
  statuses: ReadonlyMap<string, LspServerStatus>,
  languageId: string,
): string[] {
  return [...statuses.entries()]
    .filter(([, st]) => st.languageId === languageId)
    .map(([ext]) => ext);
}

/**
 * Record one language's install state and mirror it onto that language's server
 * statuses, so the footer chip, the status strip and the log view all see it
 * through the object they already read.
 *
 * A language with no status entry yet gets one. The request opens *before* the
 * start is attempted, so at the moment a download begins there is frequently no
 * server status at all — and a download nothing renders is a download the user
 * cannot tell apart from silence, which is the whole failure this feature is
 * here to avoid. The synthesised entry is honest: nothing is running, and it
 * says why.
 */
function publishInstall(
  set: (fn: (s: LspStore) => Partial<LspStore>) => void,
  get: () => LspStore,
  next: LspInstallState | undefined,
  languageId: string,
): void {
  const installs = new Map(get().installs);
  if (next) installs.set(languageId, next);
  else installs.delete(languageId);

  const statuses = new Map(get().serverStatuses);
  let touched = false;
  for (const [ext, st] of statuses) {
    if (st.languageId !== languageId) continue;
    const install = next ?? null;
    if (st.install === install) continue;
    statuses.set(ext, { ...st, install });
    touched = true;
  }
  if (next && extsForLanguage(statuses, languageId).length === 0) {
    // One entry per extension the language serves, so the chip appears under
    // whichever of them the user has open — `a.pyi` must not be the one file of
    // a Python project that shows nothing while pyright downloads.
    for (const ext of getLanguageRegistry().getConfig(languageId)?.file_extensions ?? []) {
      if (statuses.has(ext)) continue;
      statuses.set(ext, {
        serverId: '',
        languageId,
        extension: ext,
        running: false,
        status: 'starting',
        error: null,
        install: next,
      });
      touched = true;
    }
  }
  if (!touched && installs.get(languageId) === get().installs.get(languageId) && installs.size === get().installs.size) {
    return;
  }
  set(() => ({ installs, serverStatuses: statuses }));
}

/**
 * A language was detected and has no running server: decide what happens.
 *
 * Returns the decision so a caller (a test, or the settings tab) can act on it;
 * the side effect is the install state, which every surface reads.
 */
export async function ensureLanguageServer(
  languageId: string,
  note?: string,
  options: { manual?: boolean } = {},
): Promise<TriggerDecision | null> {
  if (!languageId || installInFlight.has(languageId)) return null;
  const support = supportForLanguage(languageId);
  if (!support) return null;

  const set = useLspStore.setState;
  const get = useLspStore.getState;

  const cfg = getLanguageRegistry().getConfig(languageId);
  const command = cfg?.command || support.command;
  const serverKind = classifyServerKind({
    languageId,
    command,
    autoInstallable: support.autoInstallable,
    installCommand: support.installCommand,
    // A prerequisite the probe already found is not a reason to classify the
    // server as `toolchain`. The old code passed every claim through, so a
    // working `go` still produced "gopls cannot be installed automatically
    // because go is not on this machine" and left the Install button dead.
    prerequisites: support.prerequisites.filter(
      (p) => !p.blocking || !satisfiedPrerequisites().has(p.binary),
    ),
    // From the backend's own table, fetched during init. Omitting it falls
    // back to a module constant that only listed `python`, which is what made
    // rust-analyzer resolve to a package-manager recipe instead of its managed
    // binary. `undefined` (not an empty set) so "not known yet" still defers to
    // the fallback rather than asserting nothing is managed.
    managedLanguageIds: get().managedLanguageIds ?? undefined,
    // What makes an npm server automatic instead of one-click. Absent or null
    // both mean "no private recipe", which falls through to the global-npm
    // answer — the conservative direction.
    privateNpm: npmSourceFor(get().privateNpm, languageId),
  });

  // The escape hatch, checked before anything is asked of the backend: a
  // configured binary is a deliberate choice, and HARU neither installs over
  // it nor reports it as missing. Nothing is published either — a configured
  // server that works is not something the status strip has to say.
  if (serverKind === 'configured-binary') {
    return {
      action: 'nothing-to-do' as const,
      reason: 'configured-binary' as const,
      settled: true,
      message: `using the configured binary ${command}`,
    };
  }

  installInFlight.add(languageId);
  let decision: TriggerDecision;
  let resolvedPath: string | null = null;
  let downloading = false;
  const prev = get().installs.get(languageId);
  const latchKey = latchKeyFor(languageId);
  // A manual retry is the user asking, so it is not governed by the
  // automatic-install switch — the same rule as an explicit Install button.
  // This is also the flag that goes to `lsp_resolve_binary`: that command starts
  // a managed download as a side effect, so a detection under an opt-out must
  // not call it with installs enabled.
  const autoInstallEnabled = options.manual
    ? true
    : lspAutoInstallFor(useLspSettings.getState(), currentProjectPath());
  try {
    const resolved = await resolveLspBinary(languageId, autoInstallEnabled);
    resolvedPath = resolved.path || null;
    downloading = resolved.downloading;
    // A request that is already running owns this language's state. A second
    // detection would otherwise re-decide from a stale set of facts and write
    // "not installed" over a download that is in progress — the chip would
    // flicker from progress to a failure and back on every file opened.
    if (prev && isInstallInFlight(prev.phase)) return decisionForInFlight(prev, resolvedPath);
    decision = decideTrigger({
      languageId,
      serverName: support.command || languageId,
      serverKind,
      autoInstallable: support.autoInstallable,
      installCommand: support.installCommand,
      installLine: support.installCommand.join(' '),
      notes: support.notes,
      prerequisites: support.prerequisites,
      explicitBinaryPath: null,
      resolvedPath,
      downloading,
      // A manual retry is the user asking, so it is not governed by the
      // automatic-install switch — the same rule as an explicit Install button.
      autoInstallEnabled,
      alreadyAttempted: autoInstallLatch.has(latchKey),
    });
  } finally {
    installInFlight.delete(languageId);
  }

  if (decision.action === 'auto') {
    // The latch fires here, before any state is written: a second detection
    // while the download runs must not open a second request, and a failed one
    // must not turn into a retry loop. `rearmInstall` is the only way back.
    if (!autoInstallLatch.fire(latchKey)) return decision;
    publishInstall(
      set,
      get,
      beginInstallRequest(prev, languageId, note ?? `auto-install: ${decision.message}`),
      languageId,
    );
    // A managed server is installed as a side effect of the next
    // `resolve_for_start`, so opening the request is the whole action. A
    // private-npm server is not: nothing else calls the installer, so without
    // this the request opened here would sit at "checking for an update" until
    // the user gave up. Progress arrives on `lsp-install-progress`; this
    // promise only decides success versus failure, and both are handled so a
    // rejection cannot become an unhandled promise.
    if (serverKind === 'private-npm') {
      void lspInstallPrivate(languageId).then(
        (path) => applyInstallPhase(languageId, 'Ready', { version: path || null }),
        (e: unknown) => {
          const message = e instanceof Error ? e.message : String(e);
          // The phase has to move even when the install fails, or the request
          // opened above stays in flight forever: a rejected install is the one
          // outcome that cannot be left for `lsp-install-progress` to report,
          // because the command died before it emitted anything. This is the
          // half of the hang that a notification alone does not fix.
          applyInstallPhase(languageId, 'Failed', { error: message });
          reportInstallFailure(languageId, message);
        },
      );
    }
    return decision;
  }

  // A usable binary means there is genuinely nothing to report: the server
  // either starts or fails with its own reason, and neither is the install
  // system's business.
  if (decision.settled && decision.reason === 'already-resolved') {
    if (prev?.phase === 'NotInstalled') publishInstall(set, get, undefined, languageId);
    return decision;
  }

  // A settled `Ready` outranks everything this function can decide.
  //
  // It is the state a *successful* install leaves behind, and it is reached
  // before this function can possibly have a resolved path: the re-detection
  // that runs on `Ready` asks the backend, and a backend whose managed
  // catalogue does not list this language answers "nothing there" no matter how
  // many times it is asked. Rewriting `Ready` as `NotInstalled` on the strength
  // of that answer is how a working install was reported as still-missing for
  // the rest of the session — the whole bug this guard exists to close.
  if (prev?.phase === 'Ready') return decision;

  // Everything else is a settled, visible state: the command, the toolchain, or
  // "already tried once — retry from here". Rewriting the same message on every
  // detection would churn the map and re-render the footer for no reason.
  if (prev?.phase === 'NotInstalled' && prev.error === decision.message) return decision;
  publishInstall(
    set,
    get,
    markNotInstalled(prev, languageId, decision.message, {
      // A setting the user turned off is their decision, not a problem to keep
      // reporting: the state is listed in Settings where the toggle is, and the
      // footer stays quiet rather than nagging on every file of that language.
      silent: decision.reason === 'auto-install-disabled',
    }),
    languageId,
  );
  return decision;
}

/** The decision a second detection returns while a request is already running. */
function decisionForInFlight(prev: LspInstallState, resolvedPath: string | null): TriggerDecision {
  return {
    action: resolvedPath ? 'nothing-to-do' : 'auto',
    reason: resolvedPath ? 'already-resolved' : 'already-downloading',
    settled: !!resolvedPath,
    message: resolvedPath
      ? `${prev.id} is installed at ${resolvedPath}.`
      : `Downloading ${prev.id}…`,
  };
}

/**
 * A deliberate user retry: re-arm the language's latch and try once more.
 *
 * This is the only path back into automatic installation, and it is the thing
 * the reference implementation cannot express — its process-wide `AtomicBool`
 * has no re-arm, so a single early failure cost the user the feature for the
 * rest of the session with no way to ask again.
 */
export async function rearmInstall(languageId: string): Promise<void> {
  if (!languageId) return;
  // Re-armed against the same key the automatic attempt was spent against, which
  // for a private npm recipe is the package. Re-arming the language id instead
  // would leave the package's attempt spent and the retry a silent no-op.
  const latchKey = latchKeyFor(languageId);
  autoInstallLatch.rearm(latchKey);
  installFailureLatch.rearm(latchKey);
  // The retry is the detection: it re-arms the latch and then asks again, so
  // the request it opens is the same one a first detection would have opened.
  // Writing the request here instead would leave the in-flight guard thinking a
  // download was already running and skip the very attempt that was asked for.
  await ensureLanguageServer(languageId, 'user retry', { manual: true });
}

// -- Install events -----------------------------------------------------------
//
// Two wires, one state machine. `lsp-dl-status` speaks phases (the managed
// download) and `lsp-install-progress` speaks `stage` strings (the one-click
// install); `wirePhaseToPhase` and `stageToPhase` are the two adapters, and
// everything downstream of them is shared so the wires cannot drift apart.
//
// Before this existed the one-click wire had no handler at all, which is the
// user's bug exactly: the install succeeded, `done` was emitted, and the row
// kept saying "not installed" because nothing was listening and nothing ever
// re-ran detection.

/**
 * Fold one install phase in, whichever wire it arrived on, and act on the two
 * phases that mean something: `Ready` starts the server and re-detects,
 * `Failed` names the wall it hit.
 *
 * `openRequestIfAbsent` is the difference between the wires. The managed wire
 * only ever speaks about requests HARU opened, so an event for a language with
 * no state is dropped. The one-click wire can be started from a surface that
 * never opened one — the Settings tab's Install button on a language HARU has
 * never seen a file of — and dropping those events is what left that row stuck.
 */
function applyInstallPhase(
  id: string,
  phase: LspInstallPhase,
  opts: { version?: string | null; error?: string | null; openRequestIfAbsent?: boolean } = {},
): void {
  const set = useLspStore.setState;
  const get = useLspStore.getState;

  // One package is one install. `vscode-langservers-extracted` serves five of
  // HARU's languages, so one `done` settles all five that have state; siblings
  // with none are left alone rather than invented.
  const languages = languagesForInstallEvent(get().privateNpm, get().installs, id);

  languages.forEach((languageId, index) => {
    const prev = get().installs.get(languageId);
    // Index 0 is the language the event named — a package id resolves to its
    // members instead, so nothing here can invent a state for a package.
    const base =
      prev ?? (opts.openRequestIfAbsent && index === 0
        ? beginInstallRequest(undefined, languageId, `install requested (${languageId})`)
        : undefined);
    const next = reduceDownloadStatus(base, {
      id: languageId,
      phase,
      version: opts.version ?? null,
      error: opts.error ?? null,
    });
    if (next) publishInstall(set, get, next, languageId);
  });

  if (phase === 'Ready') {
    for (const languageId of languages) void onInstallReady(languageId);
    return;
  }
  if (phase !== 'Failed') return;
  reportInstallFailure(id, opts.error ?? null);
}

/**
 * The binary landed: re-detect, then start the server that was waiting for it.
 *
 * The re-detection is the half that was missing, and it is not optional. It is
 * the only thing that re-consults `lsp_resolve_binary`, so without it the state
 * a language settles into is whatever the pre-install detection happened to
 * write, and nothing else in the process ever revisits it. It is also why the
 * `Ready` guard in `ensureLanguageServer` exists: that re-detection asks the
 * backend, and a backend with no entry for this language answers "nothing
 * there" — which must not be allowed to overwrite a successful install.
 *
 * The latch is already spent, so a server that still fails here records a start
 * error and stops: the install is not re-run underneath a crash loop.
 */
async function onInstallReady(languageId: string): Promise<void> {
  await ensureLanguageServer(languageId, 'install finished', { manual: true });
  const get = useLspStore.getState;
  const statuses = get().serverStatuses;
  for (const ext of extsForLanguage(statuses, languageId)) {
    if (statuses.get(ext)?.running) continue;
    void get().startServer(ext).catch(() => {});
  }
}

/** Say which wall the install hit, once per language. */
function reportInstallFailure(id: string, error: string | null): void {
  const support = supportForLanguage(id);
  if (error && classifyInstallFailure(error) === 'toolchain') {
    // A toolchain gate is its own message, and its own one-shot toast —
    // never folded into "the server is not installed".
    const blocking = support?.prerequisites.find((p) => p.blocking);
    if (blocking && toolchainNotificationLatch.fire(id)) {
      try {
        useStore.getState().addNotification(
          toolchainGateNotification({
            languageId: id,
            label: support?.label ?? id,
            serverName: support?.command || id,
            prerequisiteBinary: blocking.binary,
          }),
          'info',
        );
      } catch { /* standalone store during teardown */ }
      return;
    }
    // A managed server that declares no blocking toolchain has no
    // toolchain sentence to give. Falling through is the point: returning
    // here would swallow the failure entirely, which is the silent no-op
    // this whole path exists to prevent.
  }
  // Keyed like the attempt, so a package that failed for one language does not
  // produce the same sentence five times.
  if (!installFailureLatch.fire(latchKeyFor(id))) return;
  const message = describeInstallFailure(error, {
    serverName: support?.command || id,
    installLine: support?.installCommand.join(' '),
    notes: support?.notes,
  });
  try {
    useStore.getState().addNotification(message, 'error');
  } catch { /* standalone store during teardown */ }
}

interface LspStore {
  diagnostics: Map<string, LspDiagnostic[]>;
  serverStatuses: Map<string, LspServerStatus>;
  initialized: boolean;
  /** Bumped whenever open documents must re-request semantic tokens (a server
   *  restarted, or one asked for a refresh). The Monaco provider watches this
   *  instead of the client callback, so the editor has a single trigger. */
  semanticEpoch: number;
  /** Extension whose language the last epoch bump belongs to ('' = all). */
  semanticEpochExt: string;

  init: () => Promise<void>;
  destroy: () => void;
  startServer: (ext: string, rootUri?: string) => Promise<string>;
  /** Record a language as starting, so the strip can show work in progress. */
  markStarting: (ext: string) => void;
  stopServer: (ext: string) => Promise<void>;
  setDiagnostics: (uri: string, diags: LspDiagnostic[]) => void;
  clearDiagnostics: (uri: string) => void;
  getDiagnostics: (uri: string) => LspDiagnostic[];
  /** Ask every provider for `ext` (or all of them) to refetch semantic tokens. */
  bumpSemanticRefresh: (ext?: string) => void;
  /**
   * The managed install lifecycle per language id.
   *
   * Kept beside `serverStatuses` rather than instead of it: the statuses map is
   * what the surfaces read, and this is the authority the mirrored `install`
   * field is stamped from.
   */
  installs: Map<string, LspInstallState>;
  /**
   * Which prerequisite binaries a `lsp_probe_binaries` run found on PATH.
   *
   * Mirrored here rather than read from `support.ts` at each call site because
   * the surfaces that render it are React components: the probe lands
   * asynchronously after init, and a component that read the module cache
   * directly would keep showing the pre-probe answer until something unrelated
   * happened to re-render it. Replaced wholesale, so a late probe is a new
   * reference and the subscription actually fires.
   */
  satisfiedPrerequisites: ReadonlySet<string>;
  /** Every probe result, for surfaces that report what was checked. */
  prerequisiteProbes: ReadonlyMap<string, PrerequisiteProbe>;
  /**
   * Languages the backend can install on its own, straight from
   * `lsp_managed_catalog`.
   *
   * `classifyServerKind` takes this as a parameter precisely so a hardcoded
   * copy cannot rot, but the hot path (`onBeforeStart`) was not passing it and
   * silently fell back to the module constant — which listed only `python`,
   * so rust-analyzer was classified `package-manager` and offered an npm
   * recipe instead of its managed binary. Mirrored here for the same reason as
   * `satisfiedPrerequisites`: React surfaces need a snapshot that updates.
   *
   * `null` means "not known yet" (or the backend has no such command), which
   * is not the same as an empty set — the distinction is what stops the
   * fallback from taking over.
   */
  managedLanguageIds: ReadonlySet<string> | null;
  /**
   * Which languages the backend may `npm install` into a HARU-owned prefix,
   * straight from `lsp_support_manifest`'s `privateNpm` column.
   *
   * `null` means "not known yet", which resolves the same way as an index with
   * nothing in it: no language claims a private recipe, so every npm server
   * stays one-click. That is the direction to fail in — a package HARU is not
   * sure it may install by itself is one it will not install by itself.
   *
   * Mirrored for the same reason as `managedLanguageIds`: `LspAutoInstallSetting`
   * classifies rows itself to decide whether a button is "Install this globally"
   * or "Retry the automatic attempt", and a component cannot read a module cache
   * and re-render when it fills in.
   */
  privateNpm: LspNpmIndex | null;
  /**
   * Every configured language server, exactly as `lsp_list_servers` returns it.
   *
   * This is the one channel that knows about a language nobody has opened a file
   * of. `serverStatuses` is keyed on extension and only gains an entry when this
   * session attempted a start, so before this slice the footer and the
   * `view:lsp-errors` window had no way to name a failure for a server that was
   * never reached — and Settings, which had it in local `useState`, was the only
   * surface that could answer "why is this not working?". One list, three readers.
   *
   * Held raw rather than pre-joined: the rows carry the enabled flag, the source
   * and the command, and Settings renders all three. `./failures` does the join
   * into rows at read time, so a refresh cannot leave a stale derived copy behind.
   */
  servers: LspServerInfo[];
  /** A read of `servers` has completed at least once (successfully or not). */
  serversLoaded: boolean;
  /**
   * Why the last read failed, or null.
   *
   * Kept separate from "the list is empty" because they are different facts, and
   * Settings has to be able to tell them apart: an empty list on a working backend
   * is a configuration answer, an empty list after a failed read is a dead end.
   */
  serversError: string | null;
  /**
   * Re-read `servers` from the backend.
   *
   * Never rejects — a failed read leaves `servers` alone and records the reason in
   * `serversError`, so a refresh racing a start cannot blank a list that was
   * working a moment ago. Concurrent calls share one request: a burst of failed
   * starts is one read, not one per failure.
   */
  refreshServers: () => Promise<void>;
  /**
   * Flip one row's `enabled` without asking the backend.
   *
   * Settings needs the toggle to move under the cursor and be rolled back if
   * `lsp_set_enabled` rejects. That is a local write by definition — the
   * authoritative value only exists after the command returns — and the next
   * `refreshServers` replaces it either way, so nothing here can drift from the
   * registry. Split from the command so the optimistic write cannot be mistaken
   * for a successful one.
   */
  setServerEnabledLocally: (name: string, enabled: boolean) => void;
  /** A deliberate retry: re-arm this language's latch and try more. */
  retryInstall: (languageId: string) => Promise<void>;
}

export const useLspStore = create<LspStore>((set, get) => ({
  diagnostics: new Map(),
  serverStatuses: new Map(),
  initialized: false,
  semanticEpoch: 0,
  semanticEpochExt: '',
  installs: new Map(),
  satisfiedPrerequisites: new Set(),
  prerequisiteProbes: new Map(),
  managedLanguageIds: null,
  privateNpm: null,
  servers: [],
  serversLoaded: false,
  serversError: null,

  refreshServers: () => refreshServers(),

  setServerEnabledLocally: (name, enabled) => {
    set((s) => ({
      servers: s.servers.map((row) => (row.name === name ? { ...row, enabled } : row)),
    }));
  },

  init: async () => {
    if (get().initialized) return;

    // The support manifest before the configs: `startServer` resolves a
    // language id from the registry to name a failure, and the explanation for
    // a missing server is the whole point of loading it.
    await loadLanguageSupport();

    // …and then the check on the manifest's own claims. A prerequisite row says
    // "this server needs java"; without the check the explanation has to guess
    // which claims are true on this machine, and guessing is what produced
    // "because cargo was not found" on a machine with a working rustup.
    // `where`/`which` only, no spawn, and it cannot reject — so it cannot delay
    // the first start, and a backend without the command just leaves the
    // catalogue claims standing.
    const satisfied = await refreshPrerequisiteProbes();
    set({ satisfiedPrerequisites: satisfied, prerequisiteProbes: new Map(prerequisiteProbes()) });

    // The managed catalogue, fetched before any server starts so the first
    // classification already sees it. Never rejects — `null` leaves the
    // fallback in place rather than pretending the catalogue is empty.
    const managed = await fetchManagedCatalog();
    set({ managedLanguageIds: managed });

    // Which npm packages HARU may install into its own prefix, from the same
    // manifest. Read after the support manifest so the fallback table is already
    // answering, and never rejects — a null or empty index just leaves every npm
    // server on the one-click path, which is the safe direction to fail in.
    const privateNpm = await fetchPrivateNpmIndex();
    set({ privateNpm });

    const client = getLspClient();

    // The setting is a user opt-out, so it has to reach the side that can
    // actually fetch something. Applied now and on every change; the project
    // hook re-applies it when a per-project override starts applying.
    applyLspAutoInstallPolicy();
    if (!unsubscribeLspSettings) {
      unsubscribeLspSettings = useLspSettings.subscribe(() => applyLspAutoInstallPolicy());
    }

    // "A language is about to be needed." Asked before every start, by the
    // project prewarm and by a file being opened alike, because both go through
    // `LspClient.startServer` - which is also the only seam that covers the
    // editor's own provider registration.
    client.onBeforeStart = (ext, languageId) => {
      void ensureLanguageServer(languageId || ext);
    };

    // The managed install's own lifecycle. `lsp-dl-status` is the only place
    // the download's progress exists, so this subscription is what makes a
    // download visible while it happens.
    const downloadEpoch = ++downloadStatusEpoch;
    void subscribeLspDownloadStatus((event: LspDownloadStatusEvent) => {
      if (!event || typeof event.id !== 'string' || !event.id) return;
      const phase = wirePhaseToPhase(event.phase);
      if (!phase) return;
      applyInstallPhase(event.id, phase, { version: event.version, error: event.error });
    }).then((unlisten) => {
      // A teardown (or a second init) ran while `listen` was resolving: this
      // subscription already belongs to nobody, so close it instead of keeping
      // it and double-folding every event.
      if (downloadEpoch !== downloadStatusEpoch) {
        unlisten();
        return;
      }
      downloadStatusUnlistens.add(unlisten);
    });

    // The one-click install's lifecycle, on its own wire. It was unsubscribed
    // entirely, so a successful `lspInstallServer` produced no state change at
    // all: the row that asked for it kept reading "not installed" forever. The
    // stage strings are adapted by `stageToPhase`, and `openRequestIfAbsent` is
    // what lets this wire report an install whose request nobody opened — the
    // managed wire must keep dropping those.
    void subscribeLspInstallProgress((progress: LspInstallProgress) => {
      if (!progress || typeof progress.id !== 'string' || !progress.id) return;
      const phase = stageToPhase(progress.stage);
      if (!phase) return;
      // Only the two stages that carry a reason say anything worth keeping:
      // an installer log line and the failure itself. `start` and `done` would
      // otherwise pin their own message onto the state as an error string.
      const message =
        progress.stage === 'error' || progress.stage === 'output' ? progress.message : null;
      applyInstallPhase(progress.id, phase, { error: message, openRequestIfAbsent: true });
    }).then((unlisten) => {
      unlistenInstallProgress = unlisten;
    });

    // `window/showMessage` is how a server says "indexing…", "install the
    // toolchain", or "this project has no tsconfig". It used to be dropped on
    // the floor, so the only place a user could see it was the server's own
    // stderr. `window/logMessage` stays in the log view; only the user-facing
    // showMessage earns a toast.
    client.onNotification = (_serverId, method, params) => {
      if (method !== 'window/showMessage') return;
      const message = params as { type?: number; message?: string } | null;
      const text = message?.message?.trim();
      if (!text) return;
      // LSP MessageType: 1 Error, 2 Warning, 3 Info, 4 Log.
      const kind = message?.type === 1 ? 'error' : 'info';
      try {
        useStore.getState().addNotification(text, kind);
      } catch {
        // A store during teardown must not break the LSP event thread.
      }
    };

    client.onDiagnostics = (_serverId, params) => {
      const { uri, diagnostics } = params ?? {};
      if (uri) {
        get().setDiagnostics(uri, normalizeDiagnostics(diagnostics));
      }
    };

    client.onSemanticRefresh = (serverId) => {
      const ext = extForServerId(get().serverStatuses, serverId);
      if (ext) get().bumpSemanticRefresh(ext);
    };

    // A file the server has open changed on disk: its diagnostics and semantic
    // tokens are both stale.
    client.onDidSave = (serverId) => {
      const ext = extForServerId(get().serverStatuses, serverId);
      if (ext) get().bumpSemanticRefresh(ext);
    };

    // An unexpected exit is a *stopped* server, not a failed one: the
    // auto-restart machine decides whether it becomes an error, and until it
    // does there is nothing to report. Marking it failed here would put a red
    // error chip in the status strip for every crash the machine recovers from
    // on its own - the transient nag this store is supposed to avoid.
    client.onExit = (serverId) => {
      set((s) => {
        const statuses = new Map(s.serverStatuses);
        for (const [ext, st] of statuses) {
          if (st.serverId === serverId) {
            statuses.set(ext, { ...st, running: false, status: 'stopped' });
          }
        }
        return { serverStatuses: statuses };
      });
    };

    // Auto-restart lifecycle (state machine lives in lspClient). Emitted after
    // onExit, so 'restarting'/'running' overwrite the transient 'stopped'.
    client.onRestartPhase = (exts, phase, serverId) => {
      set((s) => {
        const statuses = new Map(s.serverStatuses);
        for (const ext of exts) {
          const prev = statuses.get(ext);
          const base = {
            serverId: prev?.serverId ?? '',
            languageId: prev?.languageId ?? '',
            extension: ext,
            // Preserved: a crash does not un-install a language, so the
            // download state stays attached across the restart lifecycle.
            install: (prev?.install ?? s.installs.get(prev?.languageId ?? '') ?? null) as LspInstallState | null,
          };
          if (phase === 'running') {
            // Clears the error too: a server that has recovered must stop
            // showing the previous failure, or the strip reports a problem
            // that no longer exists. Same for the origin: nothing crashed, so
            // the word must go with the reason.
            statuses.set(ext, {
              ...base,
              serverId: serverId ?? base.serverId,
              running: true,
              status: 'running',
              error: null,
              failureOrigin: null,
            });
          } else if (phase === 'restarting') {
            // Transient: the backoff timer is running and the next attempt is
            // already scheduled. Kept distinct from 'error' precisely so the
            // status strip shows ProgressDots instead of a failure.
            statuses.set(ext, { ...base, running: false, status: 'restarting', error: null, failureOrigin: null });
          } else {
            statuses.set(ext, {
              ...base,
              running: false,
              status: 'error',
              // The retry budget is spent; this is a real failure and needs a
              // reason the user can read.
              error:
                prev?.error ??
                `the ${base.languageId || ext} language server crashed repeatedly and did not stay up - restart it from Settings if it keeps happening`,
              // The one place here that is unambiguously a crash rather than a
              // start, and the whole reason the failure window needs the word: a
              // start failure and a crash carry the same shape of sentence.
              failureOrigin: 'crash',
            });
          }
        }
        // A restarted server is a new process with an empty token cache: every
        // open document of that language has to be re-asked.
        return {
          serverStatuses: statuses,
          semanticEpoch: phase === 'running' ? s.semanticEpoch + 1 : s.semanticEpoch,
          semanticEpochExt: phase === 'running' ? exts[0] ?? '' : s.semanticEpochExt,
        };
      });
    };

    // A language that cannot start at all - usually an uninstalled server, or a
    // toolchain the server needs that is missing. Two shapes, two rules:
    //
    //  * toolchain missing ? ONE notification per process, guarded by a latch.
    //    Opening the tenth Python file must not produce the tenth toast. Zed's
    //    `static DID_SHOW_NOTIFICATION` (`go.rs:76-89`) is the model.
    //  * anything else ? no toast. The status surface already shows a failed
    //    server with a clickable reason, and a toast on top of that is the nag
    //    the whole status model exists to remove.
    client.onStartFailed = (ext, explanation) => {
      // A file that is not a language gets no row here. `explainMissingServer`
      // returns an empty explanation for those on purpose — there is no server
      // ecosystem to be missing — and recording it would put a status chip with
      // a blank reason in the strip for every `.diff`, `.lock` and `.env` the
      // user opens. Nothing to report is not a failure.
      if (!hasSomethingToSay(explanation)) return;
      const languageId = explanation.languageId || ext;
      set((s) => {
        const statuses = new Map(s.serverStatuses);
        statuses.set(ext, {
          serverId: '',
          languageId,
          extension: ext,
          running: false,
          status: 'error',
          error: explanation.detail,
          // Carried across the rewrite: a start that failed while a managed
          // download is running keeps its download state, and that state is
          // what outranks this error in the status view.
          install: s.installs.get(languageId) ?? null,
          failureOrigin: 'start',
        });
        return { serverStatuses: statuses };
      });
      // The backend has just written this language's reason into its own record
      // (`record_start_failure`), so the shared list is stale from here on. One
      // refresh per failure — `refreshServers` collapses a burst into one read.
      void refreshServers();
      if (explanation.reason !== 'prerequisite-missing') return;
      const message = toolchainNotificationFor(explanation);
      if (!message) return;
      if (!toolchainNotificationLatch.fire(explanation.languageId || ext)) return;
      try {
        // 'info', not 'error': the toolchain being absent is a setup fact, not
        // something that went wrong.
        useStore.getState().addNotification(message, 'info');
      } catch { /* standalone store during teardown */ }
    };

    // One notification per language per crash burst (deduped in lspClient).
    client.onFatalFailure = (exts, languageId) => {
      try {
        useStore.getState().addNotification(
          `${languageId || exts.join(', ')} language server crashed and could not be auto-restarted. You can restart it manually from Settings.`,
          'error',
        );
      } catch { /* standalone store during teardown */ }
    };

    client.onError = (error) => {
      console.error('[LSP] Client error:', error);
    };

    // stderr is kept, not just printed: a server that fails after `initialize`
    // has already said why on stderr, and that is the only place the reason
    // exists. Dev builds additionally get the console line.
    client.onLog = (serverId, message) => {
      if (LSP_DEBUG) console.debug(`[LSP:${serverId}]`, message);
      appendServerLog(set, get, serverId, message);
    };

    await client.init();
    // After `client.init`, not before: the list itself does not depend on the
    // client, but a failure recorded during startup must land *after* this read,
    // or the read would overwrite it with the pre-failure answer. Failures call
    // `refreshServers` themselves, so the ordering costs nothing and closes the
    // window where a failure recorded during init was invisible.
    void refreshServers();
    set({ initialized: true });
  },

  destroy: () => {
    getLspClient().destroy();
    unsubscribeLspSettings?.();
    unsubscribeLspSettings = null;
    // The one-click wire is a module-level subscription, so it outlives the store
    // unless it is torn down here. Left attached, a project switch would fold
    // the previous project's install events into the next project's state.
    unlistenInstallProgress?.();
    unlistenInstallProgress = null;
    // Same for the managed-download wire; the epoch also closes a `listen` that
    // is still resolving when the teardown runs.
    downloadStatusEpoch += 1;
    for (const unlisten of downloadStatusUnlistens) unlisten();
    downloadStatusUnlistens.clear();
    // The latches are process-wide, so a teardown that leaves them spent would
    // make the *next* project inherit this one's failed attempts.
    resetAutoInstallLatches();
    // Same reasoning for the probe cache: it is a fact about the machine, but a
    // machine fact that went stale would outlive the session that checked it.
    resetPrerequisiteProbes();
    set({
      initialized: false,
      diagnostics: new Map(),
      serverStatuses: new Map(),
      installs: new Map(),
      satisfiedPrerequisites: new Set(),
      prerequisiteProbes: new Map(),
      managedLanguageIds: null,
      privateNpm: null,
    });
    // `servers` is deliberately NOT cleared here. Everything above is a fact
    // about one project's sessions; the server list and its recorded failures
    // are the backend's own bookkeeping about the machine, and `init` reads them
    // again on the way back in. Clearing them would put a red chip in the footer
    // for a second while the project switch happened, and then make the chip
    // disappear again — the flicker the status model exists to avoid.
  },

  /**
   * Start `ext`, recording *why* it failed when it does.
   *
   * The rejection still propagates - callers that want to fall through still
   * can - but the store now keeps the reason and the language id, so the status
   * surface can render "pyright-langserver is not installed" instead of a grey
   * chip that says nothing. Before this the failure left no trace at all:
   * `serverStatuses` gained no entry, so the UI could not distinguish "not
   * installed" from "never tried".
   *
   * A start that rejects does not stop here either: the install decision is
   * taken for this language, so a managed server downloads itself and the
   * `lsp-dl-status` `Ready` phase starts it again.
   */
  startServer: async (ext: string, rootUri?: string) => {
    const client = getLspClient();
    // A project switch or a toggle may have changed the answer since the last
    // start; this is the one call every store-driven start goes through.
    applyLspAutoInstallPolicy();
    const languageId = getLanguageIdFor(ext);
    try {
      const sid = await client.startServer(ext, rootUri);
      set((s) => {
        const statuses = new Map(s.serverStatuses);
        statuses.set(ext, {
          serverId: sid,
          languageId,
          extension: ext,
          running: true,
          status: 'running',
          error: null,
          install: s.installs.get(languageId) ?? null,
          failureOrigin: null,
        });
        return { serverStatuses: statuses, semanticEpoch: s.semanticEpoch + 1, semanticEpochExt: ext };
      });
      // A server that came up clears the backend's record for its language
      // (`note_start_succeeded`), so the shared list has just gone stale in the
      // *good* direction: without this refresh a recovered language keeps
      // reporting the crash it recovered from until something unrelated re-reads
      // the list.
      void refreshServers();
      return sid;
    } catch (e) {
      const reason = errorText(e);
      // A data file is not a language, so `lspClient` rejects with the empty
      // headline its explanation carries and `reason` degrades to "Error".
      // Neither is worth recording: no server is claimed, none was attempted,
      // and no install decision follows. The rejection still propagates, so
      // callers that prewarm a whole project can still count it as unavailable.
      if (!hasSomethingToSay(explainMissingServer(ext))) {
        throw e instanceof Error ? e : new Error(reason);
      }
      set((s) => {
        const statuses = new Map(s.serverStatuses);
        statuses.set(ext, {
          serverId: '',
          languageId,
          extension: ext,
          running: false,
          status: 'error',
          error: reason,
          install: s.installs.get(languageId) ?? null,
          failureOrigin: 'start',
        });
        return { serverStatuses: statuses };
      });
      // The rejection is the backend's own record being written, and the install
      // decision below can only produce more of the same, so one refresh here is
      // enough for both.
      void refreshServers();
      void ensureLanguageServer(languageId);
      throw e instanceof Error ? e : new Error(reason);
    }
  },

  /** Mark a language as starting, before the spawn resolves. */
  markStarting: (ext: string) => {
    set((s) => {
      const statuses = new Map(s.serverStatuses);
      const prev = statuses.get(ext);
      const languageId = prev?.languageId || getLanguageIdFor(ext);
      statuses.set(ext, {
        serverId: prev?.serverId ?? '',
        languageId,
        extension: ext,
        running: false,
        status: 'starting',
        error: null,
        install: s.installs.get(languageId) ?? null,
        failureOrigin: null,
      });
      return { serverStatuses: statuses };
    });
  },

  retryInstall: (languageId: string) => rearmInstall(languageId),

  stopServer: async (ext: string) => {
    await getLspClient().stopServer(ext);
    set((s) => {
      const statuses = new Map(s.serverStatuses);
      statuses.delete(ext);
      return { serverStatuses: statuses };
    });
  },

  setDiagnostics: (uri, diags) => {
    set((s) => {
      const d = new Map(s.diagnostics);
      d.set(uri, diags);
      return { diagnostics: d };
    });
    // No pushDiagnostics echo here: the Rust stdout reader already writes
    // every publishDiagnostics into the backend diagnostic store
    // (backend/src/lsp/mod.rs) and emits `diagnostics-updated`, so echoing
    // was a redundant round trip per file per publish.
  },

  clearDiagnostics: (uri) => {
    set((s) => {
      const d = new Map(s.diagnostics);
      d.delete(uri);
      return { diagnostics: d };
    });
  },

  getDiagnostics: (uri) => {
    return get().diagnostics.get(uri) ?? [];
  },

  bumpSemanticRefresh: (ext = '') => {
    set((s) => ({ semanticEpoch: s.semanticEpoch + 1, semanticEpochExt: ext }));
  },
}));
