/**
 * LSP status - the pure model behind every language-server surface.
 *
 * Adopted from Zed's `BinaryStatus` / `ServerHealth` pair
 * (`zed/crates/language_core/src/lsp_adapter.rs:10-27`) because that pair
 * encodes the distinction HARU was missing: a server that is *starting* is
 * working, a server that is *absent* is a missing install, and only a server
 * that *failed* is a failure. Three different things, three different messages.
 *
 * The rule that does the real work is `visible`. Zed's LSP button returns a
 * hidden element when there is no server and no menu
 * (`zed/crates/language_tools/src/lsp_button.rs:1386-1390`); HARU's status
 * strip instead rendered a permanently greyed `LSP ?`, which read as breakage
 * while actually meaning "nothing to say". Absence is expressed as absence.
 */

import { isInstallInFlight, type LspInstallState } from './autoInstall';

/** Zed's `BinaryStatus`. */
export type LspBinaryStatus =
  | 'none'
  | 'checkingForUpdate'
  | 'downloading'
  | 'starting'
  | 'stopping'
  | 'stopped'
  | 'failed';

/** Zed's `ServerHealth`, one notch per server. */
export type LspHealth = 'ok' | 'warning' | 'error';

/**
 * What one language's server is doing, as far as the UI is concerned.
 *
 * `error` is the reason string to show - never empty when `status` is
 * `'failed'`, because a failure without a reason is the exact silence this
 * whole module exists to remove.
 */
export interface LspServerView {
  languageId: string;
  /** Server binary name, e.g. `pyright-langserver`. '' when unknown. */
  serverName: string;
  status: LspBinaryStatus;
  health: LspHealth;
  error: string | null;
  /** Recent stderr lines, newest last. Bounded. */
  log: string[];
/**
   * A sentence to lead with instead of a generic one, when this language's
   * install lifecycle already said the useful thing ("run: npm install -g
   * pyright"). Never parsed back out of `error` - carried structurally, for the
   * same reason `MissingServerExplanation.prerequisiteBinary` is.
   */
  notice: string | null;
  /**
   * The backend's own sentence for this language's last recorded failure, when
   * there is one and this view is reporting it.
   *
   * Carried structurally rather than re-derived from `error`, for the reason the
   * field above is: the footer chip has one line to spend, and `error` is either
   * this session's paraphrase (`explainMissingServer`'s `detail`) or the whole
   * multi-line record including the server's own output. The recorded sentence is
   * the authoritative text and it is what the failure window prints in full.
   *
   * Optional because a view built by hand — or by a surface with no backend
   * record to offer — must still be a complete view.
   */
  recorded?: string | null;
  /** The install/download state this view was folded from, for the log view. */
  install: LspInstallState | null;
}

/** One extension's status, as `lspStore` holds it. */
export interface LspServerStatusLike {
  serverId: string;
  languageId: string;
  extension: string;
  running: boolean;
  status: 'starting' | 'running' | 'restarting' | 'error' | 'stopped';
  /** Present once a start has failed for a reason worth showing. */
  error?: string | null;
  /**
   * Which lifecycle wrote `error`. Not read by this module — it exists so a
   * surface can say where a failure came from without parsing its sentence, and
   * it is deliberately optional so a status built without it still renders.
   */
  failureOrigin?: 'start' | 'crash' | 'install' | null;
  /**
   * The managed install lifecycle for this language, when one is in play.
   *
   * Carried on the server status rather than beside it so the surfaces that
   * already read server statuses - the footer chip, the strip, the log view -
   * pick the download phases up without a second subscription, and so a
   * download cannot be reported for a language whose status nothing else knows.
   */
  install?: LspInstallState | null;
}

/** How the status strip should render. `null` means render nothing at all. */
export interface LspIndicator {
  tone: 'working' | 'ok' | 'warn' | 'error';
  /** Short label for the strip. */
  label: string;
  /** Sentence for the tooltip / aria-label. */
  message: string;
  /** True when clicking should open the full error text. */
  actionable: boolean;
  /** Extensions in the state that produced this indicator. */
  extensions: string[];
  /** Languages in that state, for the error text. */
  languages: string[];
}

const MAX_LOG_LINES = 40;

/** Trim an unbounded stderr tail so a chatty server cannot grow the store. */
export function boundLog(lines: readonly string[], max = MAX_LOG_LINES): string[] {
  const clean = lines.filter((l) => typeof l === 'string' && l.trim().length > 0);
  return clean.length > max ? clean.slice(clean.length - max) : clean;
}

/**
 * One server's view, from the store's status plus the client-side log tail.
 *
 * `'restarting'` maps onto `'starting'` on purpose: a crash the auto-restart
 * machine is already recovering from is *working*, and surfacing it as an error
 * would nag on every transient blip.
 *
 * The install lifecycle is folded in FIRST, and that ordering is load-bearing.
 * A start that failed because the binary is not on disk produces a `program not
 * found` error - which is true, and useless, while the very thing that fixes it
 * is downloading. So an in-flight install outranks a recorded start error (the
 * chip reports the progress, and the reason stays in the log), an install
 * failure outranks it too (the download *is* the reason), and a settled
 * "not installed" does NOT outrank a genuine start error - a crash that
 * happened after the decision was made is still a crash.
 */
export function toServerView(
  status: LspServerStatusLike,
  opts: { serverName?: string; log?: readonly string[]; recorded?: string | null } = {},
): LspServerView {
  const serverName = opts.serverName ?? '';
  const log = boundLog(opts.log ?? []);
  const install = status.install && status.install.silent ? null : (status.install ?? null);

  const base = {
    languageId: status.languageId,
    serverName,
    notice: install && install.phase === 'NotInstalled' ? install.error : null,
    // Carried, not consulted: whether a recorded failure *outranks* an in-flight
    // install is decided by the phases above, and this only supplies the words
    // when the row is a failure.
    recorded: opts.recorded ?? null,
    install,
  };

  if (install && !status.running) {
    if (isInstallInFlight(install.phase)) {
      return { ...base, status: 'downloading', health: 'ok', error: null, log };
    }
    if (install.phase === 'Failed') {
      return {
        ...base,
        status: 'failed',
        health: 'error',
        error: firstNonEmpty(install.error, status.error, `could not install ${serverName || status.languageId}`),
        log,
      };
    }
    if (install.phase === 'NotInstalled' && status.status !== 'error') {
      // Visible but not an error: the language simply has no server, and the
      // notice names the command. A failed start is handled below instead.
      return { ...base, status: 'stopped', health: 'warning', error: null, log };
    }
  }

  if (status.status === 'error') {
    return {
      ...base,
      status: 'failed',
      health: 'error',
      // A failure must never render as a bare "failed": fall back to the log's
      // last line, then to a sentence naming the server.
      error: firstNonEmpty(status.error, log[log.length - 1], `could not start ${serverName || status.languageId}`),
      log,
    };
  }
  if (status.status === 'starting' || status.status === 'restarting') {
    return { ...base, status: 'starting', health: 'ok', error: null, log };
  }
  if (status.status === 'stopped') {
    return { ...base, status: 'stopped', health: 'ok', error: null, log };
  }
  // Running maps to Zed's `BinaryStatus::None` — the process is up, so there
  // is no binary lifecycle to report. Health carries the only signal: a server
  // that has logged something since it started is worth a warning, a silent one
  // is not.
  return {
    ...base,
    status: 'none',
    health: log.length > 0 ? 'warning' : 'ok',
    error: null,
    log,
  };
}

function firstNonEmpty(...values: (string | null | undefined)[]): string {
  for (const v of values) {
    if (typeof v === 'string' && v.trim().length > 0) return v.trim();
  }
  return '';
}

/** How long a headline may be before it stops being a tooltip. */
const MAX_HEADLINE = 180;

/**
 * The backend's separator between a failure and the server's own output.
 *
 * `start_server_blocking` and `crash_message` both build their message as
 * `<the sentence> Its output was:\n<the server's stderr>`, so the marker is the
 * exact point where the sentence HARU wrote ends and the evidence begins. A
 * tooltip that stops *after* it would end on "Its output was:", which says
 * nothing; stopping before it leaves the rest where it belongs — in the window.
 */
const OUTPUT_TRAILER = /\s*Its output was:\s*$/i;

/**
 * A failure's first line, for a place that can only afford one sentence.
 *
 * The backend's recorded reason is multi-line by design — it appends the server's
 * own output after "Its output was:" — so the strip takes HARU's own sentence and
 * the full text stays in the failure window, which is where the rest of it belongs.
 *
 * Lives here rather than in `./failures` so this module stays free of the store:
 * the model is pure and is asserted pure, and a strip that can only be reasoned
 * about through a Zustand store is a strip nobody will change.
 */
export function failureHeadline(message: string): string {
  const first = message.split('\n').map((line) => line.trim()).find((line) => line.length > 0) ?? '';
  const trimmed = first.replace(OUTPUT_TRAILER, '').replace(/[\s.;:]+$/, '');
  if (!trimmed) return message.trim().slice(0, MAX_HEADLINE);
  return trimmed.length > MAX_HEADLINE ? `${trimmed.slice(0, MAX_HEADLINE - 1)}…` : trimmed;
}

/**
 * The one line the strip spends on a failure.
 *
 * Three shapes, in this order:
 *  * nothing recorded — the generic sentence, unchanged. A failure this session
 *    watched happen already has its own log body one click away, and rewriting
 *    its headline would only move the sentence away from where it is printed.
 *  * one language, and the backend recorded why — the language *and* the backend's
 *    own words. This is the reported bug: the chip could only ever say "Failed to
 *    run X" about a language whose real reason (it could not be installed, it
 *    needs a JDK, it exited with this stderr) was sitting in `lsp_list_servers`
 *    where nothing was reading it.
 *  * several — the list first, then the first real reason, because naming three
 *    servers and saying nothing about any of them is the generic sentence again.
 */
function failureMessage(failed: readonly LspServerView[], languages: readonly string[]): string {
  const recorded = failed.filter((v) => typeof v.recorded === 'string' && v.recorded.trim().length > 0);
  if (recorded.length === 0) return `Failed to run ${joinNames(languages)}. Click to show error.`;
  const first = recorded[0];
  const reason = failureHeadline(first.recorded ?? '');
  if (failed.length === 1) {
    return `${first.serverName || first.languageId}: ${reason}. Click to show error.`;
  }
  return `Failed to run ${joinNames(languages)}. ${reason} Click to show error.`;
}

/**
 * The single status strip's whole content, or `null` when there is nothing to
 * report.
 *
 * Precedence, highest first:
 *  1. any failure  ? "Click to show error" (Zed's `activity_indicator.rs:583`)
 *  2. any download or start in flight ? working, ProgressDots
 *  3. any warning  ? a running server that logged something, or a language
 *     whose server is not installed (which carries the command to fix it)
 *  4. otherwise    ? `null`, i.e. the strip renders no LSP element at all
 *
 * A stopped server with no error is *not* reportable: the user stopped it, or
 * the project has no such file open, and in neither case is there a problem to
 * report. Only a `failed` server earns an error tone — and a settled download
 * does not, because a download that finished is not a problem either.
 */
export function indicatorFor(views: readonly LspServerView[]): LspIndicator | null {
  if (views.length === 0) return null;

  const failed = views.filter((v) => v.status === 'failed');
  if (failed.length > 0) {
    const languages = unique(failed.map((v) => v.serverName || v.languageId));
    return {
      tone: 'error',
      // Count the *languages*, not the entries. `views` carries one row per file
      // extension, so a project with `.yaml` and `.yml` fails twice for one
      // server — and the chip then read "LSP 7" directly above a message
      // naming three servers.
      label: `LSP ${languages.length}`,
      message: failureMessage(failed, languages),
      actionable: true,
      extensions: unique(failed.map((v) => v.languageId)),
      languages,
    };
  }

  const working = views.filter((v) => v.status === 'starting' || v.status === 'downloading');
  if (working.length > 0) {
    const languages = unique(working.map((v) => v.serverName || v.languageId));
    const downloading = working.some((v) => v.status === 'downloading');
    return {
      tone: 'working',
      label: 'LSP',
      message: downloading
        ? `Downloading ${joinNames(languages)}…`
        : working.length === 1
          ? `Starting ${languages[0]}…`
          : `Starting ${working.length} language servers…`,
      actionable: false,
      extensions: unique(working.map((v) => v.languageId)),
      languages,
    };
  }

  const warned = views.filter((v) => v.health === 'warning');
  if (warned.length > 0) {
    // A language with no server already said the useful thing — lead with its
    // sentence (which names the command) rather than "reported a problem".
    const notice = warned.find((v) => v.notice)?.notice ?? null;
    if (notice) {
      return {
        tone: 'warn',
        label: 'LSP',
        message: `${notice} Click to show details.`,
        actionable: true,
        extensions: unique(warned.map((v) => v.languageId)),
        languages: unique(warned.map((v) => v.serverName || v.languageId)),
      };
    }
    const languages = unique(warned.map((v) => v.serverName || v.languageId));
    return {
      tone: 'warn',
      label: 'LSP',
      message: `${joinNames(languages)} reported a problem. Click to show error.`,
      actionable: true,
      extensions: unique(warned.map((v) => v.languageId)),
      languages,
    };
  }

  // Every server is either healthy-running, cleanly stopped, or absent. Nothing
  // to say - so say nothing.
  return null;
}

function unique(values: readonly string[]): string[] {
  return [...new Set(values.filter(Boolean))];
}

/** `a, b and c` — the form a sentence actually wants. */
function joinNames(names: readonly string[]): string {
  if (names.length === 0) return 'the language server';
  if (names.length === 1) return names[0];
  if (names.length === 2) return `${names[0]} and ${names[1]}`;
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}

/**
 * Build the indicator from the store's statuses directly.
 *
 * `serverNames` maps a language id to its server binary; it is what turns a
 * bare `python` into `pyright-langserver` in the message.
 *
 * `recorded` maps a language id to the backend's own sentence for that language's
 * last failure (`./failures`). It is passed in rather than read from a store so
 * this stays pure, and it is only used to *name* a failure the caller already
 * decided to report — never to invent one.
 */
export function indicatorFromStatuses(
  statuses: Iterable<LspServerStatusLike>,
  opts: {
    serverNames?: Record<string, string>;
    logs?: Record<string, string[]>;
    recorded?: Record<string, string>;
  } = {},
): LspIndicator | null {
  const serverNames = opts.serverNames ?? {};
  const logs = opts.logs ?? {};
  const recorded = opts.recorded ?? {};
  // One view per *language*. The statuses arrive keyed on file extension, so a
  // project with both `.yaml` and `.yml` yields two entries for one server;
  // without this the indicator counts, and the message names, a doubled list.
  const collapsed = oneStatusPerLanguage(statuses);
  const views: LspServerView[] = [];
  for (const status of collapsed) {
    views.push(
      toServerView(status, {
        serverName: serverNames[status.languageId] ?? '',
        log: logs[status.languageId] ?? [],
        recorded: recorded[status.languageId] ?? null,
      }),
    );
  }
  return indicatorFor(views);
}

/**
 * How much a status entry has to say, from 4 down to 1.
 *
 * Deliberately `toServerView` rather than a fresh ranking: the precedence that
 * decides which sentence a user reads is already written there, and a second
 * ranking beside it is one more thing that can disagree with it.
 */
function reportableRank(status: LspServerStatusLike, log: readonly string[]): number {
  const view = toServerView(status, { log });
  if (view.status === 'failed') return 4;
  if (view.health === 'warning') return 3;
  if (view.status === 'downloading' || view.status === 'starting') return 2;
  return 1;
}

/**
 * One status entry per language, keeping the one with most to report.
 *
 * `lspStore.serverStatuses` is keyed on **file extension**, and that has to
 * stay: `stopServer(ext)`, `appendServerLog`, `publishInstall` and the
 * per-extension provider registration all address a server by the extension of
 * the file being served. `.yaml` and `.yml` are one process, so they are two
 * entries.
 *
 * A *server* list is not keyed that way, though. A language with N extensions
 * therefore yields N rows that name the same server and the same language, and
 * a header that counts rows over-reports: a project with `.yaml`/`.yml`,
 * `.json`/`.jsonc`, `.md`/`.mdx` and `.toml` open reported "7 language servers
 * reported a problem" over 4 languages. `indicatorFor` already collapses to
 * unique language names for the one-line chip; this is the same collapse for
 * the surfaces that print a row each.
 *
 * Order is first-appearance, so a caller cannot make rows jump around as
 * extensions come and go. Ties keep the earlier entry, which makes the result
 * independent of how many siblings happen to share an extension.
 */
export function oneStatusPerLanguage<T extends LspServerStatusLike>(
  statuses: Iterable<T>,
  opts: { logs?: Record<string, string[]> } = {},
): T[] {
  const logs = opts.logs ?? {};
  const best = new Map<string, T>();
  for (const status of statuses) {
    // A language with no config has no language id, and the extension is then
    // the only thing it can be recognised by - which is exactly the case where
    // two entries for the same unknown language must still collapse.
    const key = status.languageId || status.extension;
    const incumbent = best.get(key);
    if (incumbent === undefined) {
      best.set(key, status);
      continue;
    }
    if (reportableRank(status, logs[status.languageId] ?? []) > reportableRank(incumbent, logs[incumbent.languageId] ?? [])) {
      best.set(key, status);
    }
  }
  return [...best.values()];
}

/**
 * A "not configured at all" indicator for a language HARU has no config for.
 *
 * Distinct from a failure: nothing is broken, HARU simply does not know this
 * language. The message says which server *would* serve it, so the gap is
 * legible rather than merely absent.
 */export function unsupportedLanguageIndicator(
  ext: string,
  suggestion: { label: string; command: string; args: string[] } | null,
): LspIndicator {
  const extLabel = ext.replace(/^\./, '');
  if (!suggestion) {
    return {
      tone: 'warn',
      label: 'LSP',
      message: `No language server is configured for .${extLabel} files.`,
      actionable: false,
      extensions: [extLabel],
      languages: [],
    };
  }
  const invocation = [suggestion.command, ...suggestion.args].join(' ');
  return {
    tone: 'warn',
    label: 'LSP',
    message: `No language server is installed for .${extLabel} files. ${suggestion.label} would serve them - run: ${invocation}`,
    actionable: false,
    extensions: [extLabel],
    languages: [suggestion.label],
  };
}
