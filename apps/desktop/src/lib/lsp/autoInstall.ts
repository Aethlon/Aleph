/**
 * Auto-install: the decision, the latch, and the download state machine.
 *
 * A language whose server is not installed is an *uninstalled package*, not a
 * failure — and the only useful response to it is to install it. But "install
 * it" is three different acts with three different risk profiles, and the
 * reference implementation's bug (`static AtomicBool` in
 * `zed/crates/languages/src/go.rs:76-89`) is what happens when they are
 * collapsed into one:
 *
 *  1. **Managed** — HARU downloads a server package and a private Node into
 *     `~/.haru/lsp/`. Nothing outside that directory is touched, so this can
 *     happen without asking, which is what the auto-install setting is for.
 *  2. **Private npm** — the same installer as (3) against a HARU-owned prefix.
 *     The destination is what decides the answer, so this is automatic too: the
 *     objection to automatic install was never "npm", it was "your global prefix".
 *  3. **One click** — an `npm install -g` recipe. It mutates the user's global
 *     Node installation, so it is *never* automatic. Surfacing the button is
 *     the whole job.
 *  4. **Nothing to do** — a toolchain gate (gopls needs Go, jdtls needs a JDK)
 *     or no managed artifact at all. The message is the product: which
 *     toolchain, or which command, and never a silent no-op.
 *
 * The other half of the reference bug is the latch's *scope*. A process-wide
 * `AtomicBool` fires once for the whole run and never offers again, so a
 * transient network failure at startup permanently disables auto-install for
 * every language for the rest of the session. {@link createAutoInstallLatch} is
 * per-language and re-armable: one attempt per language per process, and a
 * deliberate user retry is what clears it.
 *
 * Everything in this module is pure. The Tauri calls live in
 * `installRuntime.ts`, the store wiring in `lspStore.ts`, and the two wires are
 * bridged by {@link stageToPhase}, so the rules above can be asserted without a
 * window.
 */

import type { LspPrerequisite } from './support';

// -- Server kind --------------------------------------------------------------

/**
 * What kind of install a language's server has, which is what decides whether
 * HARU may act on its own.
 */
export type LspServerKind =
  /** `lsp.<lang>.binary.path` is set: the user named the binary. Never install. */
  | 'configured-binary'
  /** A managed artifact exists — a release binary, or a server-only package
   *  run on HARU's own private Node. Downloading it touches nothing outside
   *  `~/.haru/lsp/`, so it may be automatic. */
  | 'managed'
  /** An npm recipe the backend can run against a HARU-private prefix instead of
   *  the user's global one. Same installer, different destination, so the
   *  "rewrites your machine" objection does not apply and it may be automatic —
   *  but it is not `managed`: there is no release artifact and nothing to
   *  checksum, only a package name. */
  | 'private-npm'
  /** Distributed through a package manager (`npm install -g`, `gem install`).
   *  The recipe rewrites the user's global installation, so it is one click. */
  | 'package-manager'
  /** The install command itself needs a toolchain that is not there (Go for
   *  gopls, a JDK for jdtls, Ruby for solargraph). A genuine dead end. */
  | 'toolchain'
  /** No recipe at all: a release tarball the user unpacks themselves. */
  | 'manual';

/**
 * Languages with a managed artifact, mirroring the backend's managed catalogue
 * in `backend/src/lsp/install`. Kept as one exported constant on purpose: it is
 * the only place in the frontend that claims "HARU can fetch this itself", so
 * when the catalogue changes there is exactly one line to change.
 *
 * Note what is deliberately *absent*: `go` and `java`. gopls is built by `go
 * install` and jdtls ships as a tarball, so neither can be fetched without a
 * toolchain or a manual step — both degrade to an honest message instead.
 */
/** Languages with a managed artifact, mirroring the backend's managed catalogue. */
export const MANAGED_LANGUAGE_IDS: ReadonlySet<string> = new Set([
  // `pyright` — the server-only npm package, run on HARU's own private Node.
  // It is the ONLY entry: pyright publishes no per-platform binaries, so it is
  // the one server that genuinely cannot be satisfied by whatever npm/PATH the
  // user happens to have. Every other language is served by a real per-platform
  // release or a working recipe today, and adding one to this list without
  // adding the matching `ServerSpec` would make HARU promise an install it
  // cannot perform. The live value comes from `lsp_managed_catalog`; this is
  // only the fallback for when that command is unavailable.
  'python',
]);

// -- Private npm recipes -------------------------------------------------------

/**
 * One npm package HARU may install on its own behalf.
 *
 * The distinction that earns it its own type is the *destination*. The same
 * `npm install <package>` line is either rewritten into the user's global prefix
 * (`package-manager`, one click, never automatic) or into a HARU-owned prefix
 * under `~/.haru/lsp/` (`private-npm`, automatic). Everything downstream turns
 * on that one word, which is why it is a separate concept rather than a flag on
 * `installCommand`.
 */
export interface LspNpmSource {
  /** npm package name, e.g. `vscode-langservers-extracted`. */
  package: string;
  /** The executable it installs, e.g. `vscode-json-language-server`. */
  entry: string;
}

export interface LspNpmIndex {
  /** language id -> the recipe that serves it, or absent when it has none. */
  byLanguage: ReadonlyMap<string, LspNpmSource>;
  /**
   * package -> every language it serves.
   *
   * `vscode-langservers-extracted` publishes five of HARU's servers, so five
   * languages share one package and therefore one download. Keyed by language
   * this index does not exist and each language gets its own latch, which is how
   * five concurrent installs of one package used to be requested.
   */
  byPackage: ReadonlyMap<string, readonly string[]>;
}

const EMPTY_NPM_INDEX: LspNpmIndex = {
  byLanguage: new Map(),
  byPackage: new Map(),
};

/** The manifest case is `privateNpm`; `private_npm` is accepted for a backend
 *  built without `rename_all = "camelCase"`, same as every other row field. */
function readNpmSource(raw: unknown): LspNpmSource | null {
  if (!raw || typeof raw !== 'object') return null;
  const rec = raw as Record<string, unknown>;
  const src = (rec.privateNpm ?? rec.private_npm) as Record<string, unknown> | null | undefined;
  if (!src || typeof src !== 'object') return null;
  const pkg = src.package;
  const entry = src.entry;
  // A recipe with no package name is not a recipe. Anything less than both
  // would leave HARU unable to resolve the binary it just installed.
  if (typeof pkg !== 'string' || pkg.trim() === '') return null;
  if (typeof entry !== 'string' || entry.trim() === '') return null;
  return { package: pkg.trim(), entry: entry.trim() };
}

/**
 * Read the private-npm column out of an `lsp_support_manifest` payload.
 *
 * Takes the raw rows rather than the parsed table on purpose: `private_npm` is
 * consumed only by the install decision, and threading it through
 * `support.ts`'s `LanguageSupport` would make the explanation table — which
 * every "why is nothing happening" sentence reads — carry a field none of those
 * sentences use.
 */
export function indexNpmSources(rows: unknown): LspNpmIndex {
  if (!Array.isArray(rows)) return EMPTY_NPM_INDEX;
  const byLanguage = new Map<string, LspNpmSource>();
  const byPackage = new Map<string, string[]>();
  for (const raw of rows) {
    if (!raw || typeof raw !== 'object') continue;
    const rec = raw as Record<string, unknown>;
    const languageId = rec.languageId ?? rec.language_id;
    if (typeof languageId !== 'string' || !languageId) continue;
    const source = readNpmSource(rec);
    if (!source) continue;
    byLanguage.set(languageId, source);
    const siblings = byPackage.get(source.package);
    if (siblings) siblings.push(languageId);
    else byPackage.set(source.package, [languageId]);
  }
  return { byLanguage, byPackage };
}

/** One language's private recipe, or null when it has none. */
export function npmSourceFor(
  index: LspNpmIndex | null | undefined,
  languageId: string,
): LspNpmSource | null {
  return index?.byLanguage.get(languageId) ?? null;
}

/**
 * The key the automatic-install latch is spent against.
 *
 * The package name when there is a private recipe, the language id otherwise, so
 * five languages served by one package share a single automatic attempt instead
 * of each opening its own request for the same download. The failure and
 * notification latches are deliberately NOT keyed this way: one toast per
 * language is what a user reads, and five identical toasts is the barrage the
 * latches exist to prevent.
 *
 * No separator is added around the package name. A language id and an npm
 * package name are both opaque strings from the same backend tables, so a
 * collision is possible in principle — and the failure mode is the conservative
 * one: two unrelated languages share an attempt, so one of them waits for a Retry
 * instead of both downloading.
 */
export function installLatchKey(
  index: LspNpmIndex | null | undefined,
  languageId: string,
): string {
  return npmSourceFor(index, languageId)?.package || languageId;
}

/**
 * Every language one install event is about — and never a package name.
 *
 * The event's own id first, then every sibling of its package that already has
 * install state. Two cases fall out of the id's meaning:
 *
 *  * the backend keys the wire by *language*, and one `done` still settles the
 *    other languages the same package serves, because the same package really
 *    was installed for all of them;
 *  * the backend keys it by *package*, and the id is the package. That name must
 *    never become an `installs` key: every surface lists these rows per
 *    language, so a row named after a package would be a language the user has
 *    never heard of. Only its members are returned.
 *
 * Siblings with no state are left alone either way: an install HARU was not asked
 * about must not put a row in Settings for a language it has no file open for.
 */
export function languagesForInstallEvent(
  index: LspNpmIndex | null | undefined,
  installs: ReadonlyMap<string, LspInstallState>,
  id: string,
): string[] {
  if (index?.byPackage.has(id)) {
    return (index.byPackage.get(id) ?? []).filter((languageId) => installs.has(languageId));
  }
  const out = [id];
  const own = npmSourceFor(index, id);
  for (const languageId of own ? index?.byPackage.get(own.package) ?? [] : []) {
    if (languageId !== id && installs.has(languageId)) out.push(languageId);
  }
  return out;
}

/** The facts {@link decideTrigger} needs about one language's server. */
export interface TriggerFacts {
  languageId: string;
  /** Server binary name, e.g. `pyright-langserver`. */
  serverName: string;
  serverKind: LspServerKind;
  /** `lsp_install_server` has a recipe for it (`support.autoInstallable`). */
  autoInstallable: boolean;
  /** The private npm recipe, when the backend has one for this language. */
  privateNpm?: LspNpmSource | null;
  /** `['npm', 'install', '-g', 'pyright']` — the copy-paste line. */
  installCommand: readonly string[];
  /** Pre-rendered command, for messages. */
  installLine: string;
  /** The server's own caveat, e.g. the LLVM install line for clangd. */
  notes: string | null;
  prerequisites: readonly LspPrerequisite[];
  /**
   * The explicitly configured binary path, when the user set one. Read off the
   * registered config's `command`, which is where `lsp.<lang>.binary.path`
   * lands — an absolute path or one containing a separator is a deliberate
   * choice, not a bare binary name to be looked up on PATH.
   */
  explicitBinaryPath: string | null;
  /** What `lsp_resolve_binary` returned: a usable path, or nothing. */
  resolvedPath: string | null;
  /** Whether that call already kicked off a background install. */
  downloading: boolean;
  /** The `lspAutoInstall` setting, resolved for this project. */
  autoInstallEnabled: boolean;
  /** The per-language latch: this language's one automatic attempt is spent. */
  alreadyAttempted: boolean;
}

/** What HARU may do, and the sentence that says so. */
export type TriggerAction = 'auto' | 'one-click' | 'nothing-to-do';

/** Why the decision came out the way it did. Every branch names itself. */
export type TriggerReason =
  | 'configured-binary'
  | 'already-resolved'
  | 'managed-available'
  | 'already-downloading'
  | 'prerequisite-missing'
  | 'private-npm-available'
  | 'package-manager-recipe'
  | 'auto-install-disabled'
  | 'already-attempted'
  | 'no-managed-artifact';

export interface TriggerDecision {
  action: TriggerAction;
  reason: TriggerReason;
  /** True for a settled, non-error outcome: nothing is wrong, nothing to do. */
  settled: boolean;
  /** One sentence, always present. A decision without a sentence is a no-op. */
  message: string;
}

/** A configured command that names a file rather than a PATH entry. */
export function isExplicitBinaryPath(command: string): boolean {
  const c = command.trim();
  if (!c) return false;
  return /[\\/]/.test(c) || /^[A-Za-z]:/.test(c);
}

/**
 * Classify a server's install route.
 *
 * The order is the whole argument. `configured-binary` is first because a
 * named binary outranks every mechanism — that is what an escape hatch *is*.
 * `managed` comes before the toolchain gate because a managed artifact brings
 * its own runtime: rust-analyzer is a standalone binary and does not need
 * `cargo` to *run*, so a Rust user with no toolchain still gets working
 * completion from a download. The toolchain gate is therefore only about
 * package-manager recipes, whose install command genuinely cannot run without
 * the toolchain it is built with.
 *
 * `private-npm` sits after that gate and before the `package-manager`
 * fallthrough, and both placements are load-bearing. After, because a recipe
 * that cannot run is still a recipe that cannot run, and naming the missing
 * toolchain is the only useful sentence. Before, because the fallthrough claims
 * *every* recipe the backend has — so anything below it is dead code, which is
 * precisely how an npm language ended up permanently one-click.
 */
export function classifyServerKind(facts: {
    languageId: string;
    command: string;
    autoInstallable: boolean;
    installCommand: readonly string[];
    prerequisites: readonly LspPrerequisite[];
    managedLanguageIds?: ReadonlySet<string>;
    privateNpm?: LspNpmSource | null;
    }): LspServerKind {
    if (isExplicitBinaryPath(facts.command)) return 'configured-binary';
    // The set comes from the backend's own table via `lsp_managed_catalog`.
    // It is a parameter rather than a module constant on purpose: a hardcoded
    // copy silently rots the moment a spec is added or removed, and the
    // failure mode is a promise the backend cannot keep.
    if ((facts.managedLanguageIds ?? MANAGED_LANGUAGE_IDS).has(facts.languageId)) return 'managed';
  const blocking = facts.prerequisites.find((p) => p.blocking);
  if (blocking && facts.installCommand.length > 0) return 'toolchain';
  if (facts.privateNpm) return 'private-npm';
  if (facts.autoInstallable && facts.installCommand.length > 0) return 'package-manager';
  if (facts.autoInstallable) return 'package-manager';
  return 'manual';
}

/**
 * The trigger, as a pure function.
 *
 * Precedence, highest first:
 *  1. a configured binary path  ? nothing to do, whatever else is true
 *  2. a usable path / a download already running ? nothing to do (or keep
 *     watching), because there is nothing to install
 *  3. a toolchain gate           ? nothing to do, and name the toolchain
 *  4. a HARU-private npm recipe ? auto, subject to the setting and the latch
 *  5. a global package-manager recipe ? ONE CLICK, never automatic
 *  6. no managed artifact        ? nothing to do, and name the command
 *  7. managed                    ? auto, unless the setting is off or the
 *     language's one attempt is already spent
 *
 * The last clause is the difference from the reference implementation: a spent
 * latch is a *visible* state the user can deliberately re-arm, not a silent
 * permanent skip.
 */
export function decideTrigger(facts: TriggerFacts): TriggerDecision {
  const label = facts.serverName || facts.languageId;

  if (facts.serverKind === 'configured-binary') {
    return {
      action: 'nothing-to-do',
      reason: 'configured-binary',
      settled: true,
      message:
        `Using the language server binary configured for ${facts.languageId}: ` +
        `${facts.explicitBinaryPath ?? facts.serverName}. Aleph never installs over a configured binary.`,
    };
  }

  if (facts.resolvedPath) {
    return {
      action: 'nothing-to-do',
      reason: 'already-resolved',
      settled: true,
      message: `${label} is installed at ${facts.resolvedPath}.`,
    };
  }

  if (facts.downloading) {
    return {
      action: 'auto',
      reason: 'already-downloading',
      settled: false,
      message: `Downloading ${label}…`,
    };
  }

  if (facts.serverKind === 'toolchain') {
    const blocking = facts.prerequisites.find((p) => p.blocking);
    const toolchain = blocking ? `${blocking.binary} (${blocking.detail})` : 'a missing toolchain';
    return {
      action: 'nothing-to-do',
      reason: 'prerequisite-missing',
      settled: false,
      message:
        `${label} cannot be installed automatically: it is built with ${toolchain}, which is not ` +
        `on this machine. Install that first, then${facts.installLine ? ` run: ${facts.installLine}` : ' restart Aleph'}.`,
    };
  }

  // Ahead of `package-manager` because that branch returns unconditionally: a
  // `private-npm` row placed below it would be unreachable, which is exactly the
  // state this language was in for as long as the recipe was global. Behind
  // `toolchain` because a recipe whose install command cannot run still cannot
  // run, and the missing toolchain is the only sentence that helps.
  if (facts.serverKind === 'private-npm') {
    const refusal = automaticGateRefusal(facts, label);
    if (refusal) return refusal;
    return {
      action: 'auto',
      reason: 'private-npm-available',
      settled: false,
      message: `Installing ${label} into Aleph's own directory…`,
    };
  }

  if (facts.serverKind === 'package-manager') {
    return {
      action: 'one-click',
      reason: 'package-manager-recipe',
      settled: false,
      message:
        `${label} installs from a package manager, which changes your global ` +
        `${facts.installCommand[0] ?? 'system'} installation — so Aleph will not do it for you. ` +
        `Run: ${facts.installLine}`,
    };
  }

  if (facts.serverKind === 'manual') {
    return {
      action: 'nothing-to-do',
      reason: 'no-managed-artifact',
      settled: false,
      message:
        `Aleph has no managed download for ${label}.` +
        (facts.notes ? ` ${facts.notes}` : ''),
    };
  }

  // Managed, and none of the above ruled it out.
  const refusal = automaticGateRefusal(facts, label);
  if (refusal) return refusal;

  return {
    action: 'auto',
    reason: 'managed-available',
    settled: false,
    message: `Downloading ${label}…`,
  };
}

/**
 * The two gates every automatic path shares, or `null` when neither applies.
 *
 * Factored out because two branches return `auto` and each would otherwise have
 * to carry its own copy of the setting check and the latch check — and the copy
 * that drifts is the one that silently re-enables automatic installs.
 */
function automaticGateRefusal(facts: TriggerFacts, label: string): TriggerDecision | null {
  if (!facts.autoInstallEnabled) {
    return {
      action: 'nothing-to-do',
      reason: 'auto-install-disabled',
      settled: true,
      message:
        `Auto-installing language servers is off, so ${label} was not downloaded. ` +
        `Turn it on in Settings ? Language Servers, or install it yourself${facts.installLine ? `: ${facts.installLine}` : '.'}`,
    };
  }
  if (facts.alreadyAttempted) {
    return {
      action: 'nothing-to-do',
      reason: 'already-attempted',
      settled: false,
      message:
        `Aleph already tried to download ${label} once and it did not finish. ` +
        `Click Retry to try again, or install it yourself${facts.installLine ? `: ${facts.installLine}` : '.'}`,
    };
  }
  return null;
}

// -- The latch ----------------------------------------------------------------

export interface AutoInstallLatch {
  /** True the first time for `languageId`; false for every call after. */
  fire: (languageId: string) => boolean;
  /** True when this language's automatic attempt is already spent. */
  has: (languageId: string) => boolean;
  /**
   * Forget one language, so the next detection may try again.
   *
   * This is the deliberate-retry path and nothing else calls it. The reference
   * implementation has no equivalent, which is why a single failure at startup
   * disabled auto-install for the rest of the process.
   */
  rearm: (languageId: string) => void;
  /** Forget every language — teardown and tests only. */
  reset: () => void;
}

/**
 * One automatic attempt per language per process, re-armable on purpose.
 *
 * A closure over a Set rather than a module-level boolean for the same reason
 * `missing.ts` builds it that way: a module singleton leaks between test
 * cases and hides the very bug this guards against.
 */
export function createAutoInstallLatch(): AutoInstallLatch {
  const spent = new Set<string>();
  return {
    fire: (languageId) => {
      if (!languageId || spent.has(languageId)) return false;
      spent.add(languageId);
      return true;
    },
    has: (languageId) => spent.has(languageId),
    rearm: (languageId) => {
      spent.delete(languageId);
    },
    reset: () => spent.clear(),
  };
}

/** The process-wide latch. One instance, shared by every caller. */
export const autoInstallLatch = createAutoInstallLatch();

/** One failure notification per language — see `lspStore`. */
export function createFailureLatch(): AutoInstallLatch {
  return createAutoInstallLatch();
}

// -- Download state machine ---------------------------------------------------

/**
 * The phases of one managed install.
 *
 * `CheckingForUpdate | Downloading | Installing` are in flight; `Ready` and
 * `Failed` are terminal. `NotInstalled` is not a wire phase — it is the settled
 * local state for "there is nothing to download and nothing automatic to do",
 * which is a visible state (so the user can retry) but never an error tone.
 */
export type LspInstallPhase =
  | 'Idle'
  | 'CheckingForUpdate'
  | 'Downloading'
  | 'Installing'
  | 'Ready'
  | 'Failed'
  | 'NotInstalled';

export const INSTALL_IN_FLIGHT: ReadonlySet<LspInstallPhase> = new Set<LspInstallPhase>([
  'CheckingForUpdate',
  'Downloading',
  'Installing',
]);

export function isInstallInFlight(phase: LspInstallPhase): boolean {
  return INSTALL_IN_FLIGHT.has(phase);
}

export function isInstallTerminal(phase: LspInstallPhase): boolean {
  return phase === 'Ready' || phase === 'Failed';
}

export interface LspInstallState {
  /** Language id, the key the `lsp-dl-status` event carries. */
  id: string;
  phase: LspInstallPhase;
  /** Resolved version once known, e.g. `1.1.414`. */
  version: string | null;
  /** The reason, for `Failed` and for the degradation branches. */
  error: string | null;
  /**
   * Monotonic request counter. Bumped by {@link beginInstallRequest} so a
   * settled request is distinguishable from the one that superseded it.
   */
  requestId: number;
  /** Bounded, newest last. The read-only log behind "Click to show error". */
  log: string[];
  /**
   * A settled "not installed" the status strip must not report.
   *
   * Set for the one case where the absence is the user's own decision rather
   * than a problem: auto-install turned off. The state still exists — Settings
   * lists it next to the toggle that caused it — but a chip that appeared every
   * time a .py file was opened, explaining a setting the user had just set, is
   * the nag this whole status model exists to remove.
   */
  silent?: boolean;
}

/** Wire shape of `lsp-dl-status`. `phase` is validated, not trusted. */
export interface LspDownloadStatusEvent {
  id: string;
  phase: string;
  version?: string | null;
  error?: string | null;
}

/** Cap on the retained install log tail per language. */
export const INSTALL_LOG_LINES = 40;

const WIRE_PHASES: ReadonlySet<string> = new Set<LspInstallPhase>([
  'CheckingForUpdate',
  'Downloading',
  'Installing',
  'Ready',
  'Failed',
]);

/**
 * The `stage` strings `lsp-install-progress` carries, and the phase each one is.
 *
 * The one-click wire speaks a different vocabulary from `lsp-dl-status`, and
 * nothing in the repo bridged them: a `done` event went straight into
 * `reduceDownloadStatus`, failed its `WIRE_PHASES` membership test and was
 * dropped. So a successful install left the row saying "not installed" forever.
 * This table is that bridge, and it is explicit rather than inferred — `output`
 * in particular means "a line of installer output arrived", which is *not* a
 * state transition and must never be treated as one that can reopen a settled
 * request.
 */
const STAGE_PHASES: ReadonlyMap<string, LspInstallPhase> = new Map([
  ['start', 'CheckingForUpdate'],
  ['output', 'Installing'],
  ['done', 'Ready'],
  ['error', 'Failed'],
]);

/**
 * `lsp-install-progress`'s `stage` -> the phase it means, or `null` for a stage
 * the contract does not define.
 *
 * `null` rather than a guess, for the same reason `reduceDownloadStatus` refuses
 * an unknown wire phase: an unrecognised stage is dropped, not turned into a
 * state the UI will then have to unpick.
 */
export function stageToPhase(stage: unknown): LspInstallPhase | null {
  if (typeof stage !== 'string') return null;
  return STAGE_PHASES.get(stage.trim().toLowerCase()) ?? null;
}

function pushLog(log: readonly string[], line: string): string[] {
  const next = [...log, line];
  return next.length > INSTALL_LOG_LINES ? next.slice(next.length - INSTALL_LOG_LINES) : next;
}

/**
 * `lsp-dl-status`'s own `phase` -> the phase it names, or `null` for one the
 * contract does not define.
 *
 * The sibling of {@link stageToPhase} for the managed wire. Both exist so the
 * store has one vocabulary to act on and neither wire's strings are trusted.
 */
export function wirePhaseToPhase(phase: unknown): LspInstallPhase | null {
  if (typeof phase !== 'string') return null;
  return WIRE_PHASES.has(phase) ? (phase as LspInstallPhase) : null;
}

/**
 * Open a request, or re-arm one.
 *
 * The *only* way out of a terminal state. `reduceDownloadStatus` refuses to
 * reopen a settled request on its own, because the wire event carries no
 * request identity: a `Downloading` line from a superseded attempt is
 * indistinguishable from one belonging to the current attempt, and honouring it
 * would strand the UI in a progress state that nothing will ever leave.
 * A deliberate retry therefore has to say so by beginning a request.
 */
export function beginInstallRequest(
  prev: LspInstallState | undefined,
  id: string,
  note?: string,
): LspInstallState {
  const requestId = (prev?.requestId ?? 0) + 1;
  return {
    id,
    phase: 'CheckingForUpdate',
    version: null,
    error: null,
    requestId,
    log: pushLog(
      prev?.log ?? [],
      note ?? `request #${requestId}: checking for an update (${id})`,
    ),
  };
}

/** A settled, visible "not installed" state — the user can retry from here. */
export function markNotInstalled(
  prev: LspInstallState | undefined,
  id: string,
  reason: string,
  opts: { silent?: boolean } = {},
): LspInstallState {
  return {
    id,
    phase: 'NotInstalled',
    version: null,
    error: reason,
    requestId: (prev?.requestId ?? 0) + 1,
    log: pushLog(prev?.log ?? [], reason),
    ...(opts.silent ? { silent: true } : {}),
  };
}

function describeEvent(event: LspDownloadStatusEvent): string {
  const version = typeof event.version === 'string' && event.version ? ` ${event.version}` : '';
  const error = typeof event.error === 'string' && event.error.trim() ? ` — ${event.error.trim()}` : '';
  return `${event.phase}${version}${error}`;
}

/**
 * Fold one `lsp-dl-status` event into a language's install state.
 *
 * Rules, in order:
 *  * an event for a language with no state is ignored — HARU never asked, so
 *    the answer is not about anything on screen;
 *  * an event whose `id` is not this state's language is ignored, so a burst of
 *    events for several downloads cannot be folded into whichever one is
 *    currently being reduced;
 *  * a phase the contract does not define is ignored rather than guessed at;
 *  * a *terminal* state absorbs late in-flight events. This is the
 *    stale/superseded-request rule: after `Failed` or `Ready`, a trailing
 *    `Downloading` from the attempt that has already been overtaken must not
 *    reopen the progress state, because nothing will ever close it again. The
 *    line is kept in the log so the evidence is not lost;
 *  * `Failed` never overwrites an existing failure — the first reason is the
 *    real one.
 */
export function reduceDownloadStatus(
  prev: LspInstallState | undefined,
  event: LspDownloadStatusEvent,
): LspInstallState | undefined {
  if (!prev || typeof event?.id !== 'string' || !event.id) return prev;
  if (event.id !== prev.id) return prev;
  if (!WIRE_PHASES.has(event.phase)) return prev;
  const phase = event.phase as LspInstallPhase;
  const line = describeEvent(event);

  if (isInstallTerminal(prev.phase) && !isInstallTerminal(phase)) {
    return {
      ...prev,
      log: pushLog(prev.log, `ignored a late "${line}" from a superseded request`),
    };
  }
  if (prev.phase === 'Failed' && phase === 'Failed') {
    return { ...prev, log: pushLog(prev.log, line) };
  }
  // A settled `Ready` re-confirming itself is not news. `lsp-dl-status` is
  // emitted from the resolve path, which the prewarm and every `startServer`
  // retry re-enter, so an installed server reported `Ready` on every one of them
  // and the log filled with dozens of identical lines until it pushed the real
  // reason out of the visible tail. A version that actually moved is still
  // worth a line; a repeat of the same version is silence.
  if (prev.phase === 'Ready' && phase === 'Ready') {
    const version =
      typeof event.version === 'string' && event.version ? event.version : prev.version;
    if (version === prev.version) return prev;
    return { ...prev, version, log: pushLog(prev.log, line) };
  }

  const version =
    typeof event.version === 'string' && event.version ? event.version : prev.version;
  const error =
    phase === 'Failed'
      ? (typeof event.error === 'string' && event.error.trim()) || `could not install ${prev.id}`
      : phase === 'Ready'
        ? null
        : prev.error;

  return { ...prev, phase, version, error, log: pushLog(prev.log, line) };
}

/** One language's slice of the store's install map, folded. */
export function reduceInstallMap(
  prev: ReadonlyMap<string, LspInstallState>,
  event: LspDownloadStatusEvent,
): Map<string, LspInstallState> {
  const current = prev.get(event?.id ?? '');
  const next = reduceDownloadStatus(current, event);
  if (next === current) return prev instanceof Map ? prev : new Map(prev);
  const out = new Map(prev);
  if (next) out.set(event.id, next);
  return out;
}

// -- Degradation --------------------------------------------------------------

/** What kind of wall the install hit. Never guess: an unrecognised error is
 *  reported verbatim rather than filed under a convenient category. */
export type InstallFailureKind = 'network' | 'permission' | 'toolchain' | 'unknown';

export function classifyInstallFailure(error: string | null | undefined): InstallFailureKind {
  const e = (error ?? '').toLowerCase();
  if (!e) return 'unknown';
  if (/econnrefused|econnreset|enotfound|etimedout|dns|network|offline|unreachable|timed out|proxy/.test(e)) {
    return 'network';
  }
  if (/eperm|eacces|access is denied|permission denied|read-only|os error 5|not permitted/.test(e)) {
    return 'permission';
  }
  if (/no such file or directory|is not recognized|cannot find|not found|enoent|os error 2/.test(e)) {
    return 'toolchain';
  }
  return 'unknown';
}

/**
 * What the user is told when the managed path did not produce a binary.
 *
 * The three honest answers are distinct on purpose: no network, a blocked
 * write, and a missing toolchain need three different sentences and three
 * different next steps. Collapsing them into "install failed" is the silent
 * no-op this module exists to prevent.
 */
export function describeInstallFailure(
  error: string | null | undefined,
  facts: { serverName: string; installLine?: string; notes?: string | null },
): string {
  const label = facts.serverName || 'the language server';
  const kind = classifyInstallFailure(error);
  const tail = facts.installLine ? ` You can install it yourself: ${facts.installLine}` : '';

  switch (kind) {
    case 'network':
      return (
        `Aleph could not download ${label} — the request could not reach the network. ` +
        `Check your connection or proxy, then retry.${tail}`
      );
    case 'permission':
      return (
        `Aleph could not write the managed language server directory for ${label} — the ` +
        `filesystem refused the write. Check the permissions on ~/.haru, then retry.${tail}`
      );
    case 'toolchain':
      return (
        `Aleph could not download ${label} — a toolchain or runtime it needs is missing.` +
        (facts.notes ? ` ${facts.notes}` : '') + tail
      );
    default:
      return (
        `Aleph could not download ${label}${error ? `: ${error}` : ''}.` +
        `${tail} The full log is one click away from the status bar.`
      );
  }
}

/** Toolchain gates get their own one-shot notification, never an error toast. */
export function toolchainGateNotification(facts: {
  languageId: string;
  label: string;
  serverName: string;
  prerequisiteBinary: string;
}): string {
  return (
    `Could not install the ${facts.label} language server ${facts.serverName}, ` +
    `because ${facts.prerequisiteBinary} was not found.`
  );
}
