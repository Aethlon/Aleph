/**
 * The missing-server explanation: the fix for the "0 servers" dead-end.
 *
 * A language HARU knows about but whose server is not installed is not an error.
 * It is an uninstalled package, and the whole value of knowing the language is
 * that the install command can be shown. So the answer here is always concrete:
 * the server's name, the exact command, and any toolchain that command needs.
 *
 * The toolchain case gets its own shape because it is not actionable from
 * inside HARU. `"Could not install the Go language server gopls, because go was
 * not found."` (Zed, `zed/crates/languages/src/go.rs:78-79`) is the model: the
 * user cannot fix this with a button, so telling them which toolchain to
 * install is the entire message.
 *
 * …but only once the toolchain is known to be *absent*. `support.prerequisites`
 * records what a server would need; treating `blocking: true` as proof of
 * absence made HARU report a working JDK 17 and a working rustup as missing, and
 * send the user off to install them. The evidence arrives as a parameter
 * (`satisfied`), so this stays pure and a probe on the real PATH decides what is
 * said.
 *
 * The other rule the templates obey: say what is wrong, say the one thing to do,
 * and never claim to know something that has not been checked. A sentence is
 * printed once (`unstatedPrerequisites`), and "run: …" is only offered when
 * there is a command to run.
 *
 * "Something that has not been checked" is now a state of its own rather than a
 * conclusion. Two things that are not languages used to be reported as gaps in
 * HARU's language registry — the data formats (`.diff`, `.env`, `.gitignore`),
 * where there is no server ecosystem to be missing, and every extension whose
 * row had not arrived yet, where the claim was about an unloaded table. They get
 * `not-applicable` and `not-checked` respectively; `not-configured` now means
 * the table was consulted and the answer was no.
 */

import { isDataFileExtension, isLanguageSupportLoaded, supportForExtension, type LanguageSupport, type LspPrerequisite } from './support';

export type MissingServerReason =
  /**
   * HARU has checked its language table and there is genuinely no server for
   * this extension. A real gap, and the only one of these worth a registry
   * sentence — see `not-checked` for the state it must not be confused with.
   */
  | 'not-configured'
  /**
   * HARU has not finished reading its language table, so nothing is known
   * either way. Never a verdict: a lookup that lands in this branch is a lookup
   * that arrived before the answer did.
   */
  | 'not-checked'
  /**
   * The extension names a data format, not a language — a diff, a lockfile, a
   * .env, a .gitignore. There is no server ecosystem for these and nothing a
   * user could install, so there is nothing to say. `headline` and `detail` are
   * both empty and a surface must render nothing.
   */
  | 'not-applicable'
  /** HARU has a config; its server is not installed. */
  | 'not-installed'
  /** A toolchain the install itself needs is absent - a genuine dead end. */
  | 'prerequisite-missing'
  /** Installed and satisfied, yet the start failed - a real failure. */
  | 'failed';

export interface MissingServerExplanation {
  reason: MissingServerReason;
  /** 'python' — '' when the language is unknown to HARU. */
  languageId: string;
  /** 'Python' — for the sentence. */
  label: string;
  /** `.py` without the dot. */
  ext: string;
  /** `pyright-langserver`, or '' when there is no server for this language. */
  server: string;
  /**
   * The blocking prerequisite's binary name, e.g. `go`. Empty unless the reason
   * is `prerequisite-missing`.
   *
   * Carried structurally rather than parsed back out of a prose sentence: the
   * notification has to name the exact binary that was missing, and a sentence
   * that happens to start with the wrong word would produce "because install
   * was not found".
   */
  prerequisiteBinary: string;
  /** `['npm', 'install', '-g', 'pyright']`, [] when there is no one-liner. */
  installCommand: string[];
  /** Rendered form of installCommand, ready to copy. '' when there is none. */
  installLine: string;
  /** True when HARU can run the install itself rather than just naming it. */
  autoInstallable: boolean;
  /** Toolchain sentences, e.g. the Go one. Empty when nothing is missing. */
  prerequisites: string[];
  /** The one-sentence headline the UI leads with. */
  headline: string;
  /** Full sentence including the command, for a tooltip or a body paragraph. */
  detail: string;
}

/** Shell-quoting is deliberately absent: these are copy-paste lines for a
 *  terminal prompt, and over-quoting (`npm` ? `"npm"`) is what makes a copy
 *  line look wrong when it is not. The commands are static and contain no
 *  user input - see `valid_binary_token` on the Rust side for the rule. */
export function renderInstallCommand(command: readonly string[]): string {
  return command.filter((part) => part.length > 0).join(' ');
}

/** Append a full stop only when the text does not already end in one. */
function sentence(text: string): string {
  return /[.!?]$/.test(text.trim()) ? text.trim() : `${text.trim()}.`;
}

function extensionOf(nameOrPath: string): string {
  const base = nameOrPath.split(/[\\/]/).pop() ?? nameOrPath;
  const m = /\.([A-Za-z0-9]+)$/.exec(base);
  return (m?.[1] ?? nameOrPath).toLowerCase();
}

/**
 * The blocking prerequisites a probe has NOT cleared.
 *
 * This is the one predicate the whole module turns on, and its default matters
 * more than it looks: with no probe data (`satisfied` undefined) every blocking
 * prerequisite counts as absent, which is exactly the behaviour that shipped
 * before probing existed. So an unprobed catalogue keeps its old explanations
 * instead of inventing a new failure mode, and a probed one stops claiming a
 * toolchain is absent the moment the toolchain is found.
 */
function absentBlocking(
  prerequisites: readonly LspPrerequisite[],
  satisfied?: ReadonlySet<string>,
): LspPrerequisite[] {
  return prerequisites.filter((p) => p.blocking && !satisfied?.has(p.binary));
}

/**
 * Explain why a file's language has no working server.
 *
 * `startError` is the rejection from `lsp_start`, when there was one. It is
 * what distinguishes "not installed" from "installed and broken", and the two
 * need different sentences: the first is a command to run, the second is a bug
 * report.
 *
 * `satisfied` is what a `lsp_probe_binaries` run found on the real PATH. It is a
 * parameter rather than a module read so this stays a pure function: the same
 * catalogue produces different sentences on two different machines, and that
 * difference has to be testable without a machine. Absent means "nothing known
 * satisfied".
 */
export function explainMissingServer(
  fileNameOrExt: string,
  startError?: string | null,
  satisfied?: ReadonlySet<string>,
): MissingServerExplanation {
  const ext = extensionOf(fileNameOrExt);
  const support = supportForExtension(ext);

  if (!support) {
    // Data file, not a language. Checked before the table is consulted so this
    // is not a verdict about a table of any state: a `.diff` has no server
    // ecosystem whether or not the manifest has loaded, and reporting it as a
    // gap in the language registry is how one project produced eight lines
    // telling the user HARU had a hole where there was a format.
    if (isDataFileExtension(ext)) {
      return {
        reason: 'not-applicable',
        languageId: '',
        label: `.${ext}`,
        ext,
        server: '',
        prerequisiteBinary: '',
        installCommand: [],
        installLine: '',
        autoInstallable: false,
        prerequisites: [],
        // Empty on purpose. A surface that renders `headline` for a
        // `not-applicable` row renders a blank line, which is the house rule
        // for a healthy state with nothing to say.
        headline: '',
        detail: '',
      };
    }

    // The table has not been read. Saying "HARU has no configuration for .x"
    // here is HARU claiming to know something it has not checked — the exact
    // failure this branch used to produce, and it did so for `.json`, `.yml`
    // and `.md` in a project that had `vscode-json-language-server`,
    // `yaml-language-server` and `vscode-markdown-language-server` configured.
    // So: say what is true, which is that the answer is not in yet.
    if (!isLanguageSupportLoaded()) {
      return {
        reason: 'not-checked',
        languageId: '',
        label: `.${ext}`,
        ext,
        server: '',
        prerequisiteBinary: '',
        installCommand: [],
        installLine: '',
        autoInstallable: false,
        prerequisites: [],
        headline: `Aleph has not finished checking .${ext} files.`,
        detail:
          `The language-server table is still loading, so Aleph cannot say yet whether a server is ` +
          `configured for .${ext} files. Nothing is known to be wrong with this file.`,
      };
    }

    // Consulted, and genuinely absent. This is the honest gap, and it is kept:
    // `.toml`, `.bat`, `.properties` and `.gradle` are languages with real
    // servers HARU does not ship, and a user who wants one needs to be told.
    return {
      reason: 'not-configured',
      languageId: '',
      label: `.${ext}`,
      ext,
      server: '',
      prerequisiteBinary: '',
      installCommand: [],
      installLine: '',
      autoInstallable: false,
      prerequisites: [],
      headline: `No language server is configured for .${ext} files.`,
      detail:
        `Aleph has no configuration for .${ext} files, so completion, hovers and diagnostics are ` +
        `unavailable for them. This is a gap in Aleph's language registry, not a problem with the ` +
        `project - a custom server can be registered for this extension from Settings.`,
    };
  }

  const installLine = renderInstallCommand(support.installCommand);
  const invocation = renderInstallCommand([support.command, ...support.args]);
  const serverLabel = support.command || support.languageId;
  const missing = absentBlocking(support.prerequisites, satisfied);

  if (startError) {
    // Precedence, and it is not negotiable: a server that RAN and failed gets the
    // run failure and the server's own output, full stop. Layering prerequisite
    // advice on top of that is how one rust-analyzer crash became three
    // incompatible stories — "it did not start", "cargo was not found", and
    // "install: not installed" — while a perfectly good rustup sat at
    // ~/.cargo/bin. The clause survives only when the probe says a toolchain is
    // genuinely absent, which is the one case where the advice is real.
    const detail =
      `Aleph ran \`${invocation}\` and it did not start: ${startError}` +
      (missing.length > 0
        ? ` Check the prerequisites: ${missing.map((p) => p.detail).join('; ')}.`
        : '');
    return {
      reason: 'failed',
      languageId: support.languageId,
      label: support.label,
      ext,
      server: support.command,
      prerequisiteBinary: '',
      installCommand: support.installCommand,
      installLine,
      autoInstallable: false,
      prerequisites: missing.map((p) => p.detail),
      headline: `${support.label} language server failed to start.`,
      detail,
    };
  }

  // Toolchain-first, and only for a *blocking* prerequisite the probe has not
  // cleared. A server that needs Go installed cannot be installed by naming its
  // npm command, because the npm command is itself built with Go. Node is not in
  // this branch: npm already refuses to run without it, so the install line
  // stands on its own.
  const [blocking] = missing;
  if (blocking) {
    // Say the sentence once, and only promise a next command when there is one.
    // The unconditional "Once it is installed, run: " used to end a server with
    // no one-line install (jdtls) on a colon and nothing after it.
    const remedy = installLine
      ? `Once it is installed, run: ${installLine}`
      : support.notes ?? `Aleph has no one-line install for ${serverLabel} — see its documentation.`;
    return {
      reason: 'prerequisite-missing',
      languageId: support.languageId,
      label: support.label,
      ext,
      server: support.command,
      prerequisiteBinary: blocking.binary,
      installCommand: support.installCommand,
      installLine,
      autoInstallable: false,
      prerequisites: support.prerequisites.map((p) => p.detail),
      headline: `Could not install the ${support.label} language server ${support.command}, because ${blocking.binary} was not found.`,
      detail: `${blocking.detail}. ${remedy}`,
    };
  }

  // The catalogue's `notes` already end in a period in most entries, so an
  // unconditional `.` produced "…releases)..". Sentence-join instead.
  const detail = installLine
    ? `${serverLabel} would serve .${ext} files but is not installed. Run: ${installLine}`
    : sentence(
        `${serverLabel} would serve .${ext} files but is not installed, and Aleph has no one-line ` +
        `install for it — ${support.notes ?? 'see the server\'s documentation'}`,
      );

  return {
    reason: 'not-installed',
    languageId: support.languageId,
    label: support.label,
    ext,
    server: support.command,
    prerequisiteBinary: '',
    installCommand: support.installCommand,
    installLine,
    autoInstallable: support.autoInstallable,
    prerequisites: [],
    headline: `${serverLabel} is not installed, so .${ext} files get no language support.`,
    detail,
  };
}

/**
 * Whether a surface should render this explanation at all.
 *
 * False for exactly one reason: the file is a data format rather than a language
 * (`not-applicable`), and there is nothing to say about it. A list surface
 * filters on this before rendering a row per extension, so a project full of
 * `.lock`, `.diff` and `.env` files does not print a blank line for each.
 *
 * Every other reason is worth a sentence — including `not-checked`, because "I
 * have not looked yet" is the truth, and silence would make an unconsulted
 * table indistinguishable from a language HARU has no server for.
 */
export function hasSomethingToSay(explanation: MissingServerExplanation): boolean {
  return explanation.reason !== 'not-applicable';
}

/**
 * The prerequisite sentences that are not already in the explanation above them.
 *
 * `prerequisites` is the catalogue's list and `detail` is the sentence that leads
 * with one of those entries; rendering both verbatim is how
 * "eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH
 * first" appeared twice in one report. A sentence already stated in the headline
 * or the detail is dropped from the list rather than printed again.
 */
export function unstatedPrerequisites(explanation: MissingServerExplanation): string[] {
  const stated = `${explanation.headline}\n${explanation.detail}`;
  return explanation.prerequisites.filter((sentence) => sentence.length > 0 && !stated.includes(sentence));
}

/**
 * One-shot latch.
 *
 * Zed guards its toolchain notification with
 * `static DID_SHOW_NOTIFICATION: AtomicBool`
 * (`zed/crates/languages/src/go.rs:76-89`) so opening the tenth Go file does
 * not produce the tenth toast. This is the frontend equivalent: one notification
 * per process per key, no matter how many files of that language get opened.
 *
 * Modelled as a closure over a Set rather than a module-level boolean so each
 * caller can hold its own latch and tests can make a fresh one - a module-level
 * singleton would leak state between test cases in a way that hides the very
 * bug this guards against.
 */
export function createOneShotLatch(): {
  /** True the first time only. */
  fire: (key: string) => boolean;
  /** Forget every key - only for teardown and tests. */
  reset: () => void;
  has: (key: string) => boolean;
} {
  const fired = new Set<string>();
  return {
    fire: (key) => {
      if (fired.has(key)) return false;
      fired.add(key);
      return true;
    },
    reset: () => fired.clear(),
    has: (key) => fired.has(key),
  };
}

/**
 * The shared latch. One process, one notification per missing toolchain.
 */
export const toolchainNotificationLatch = createOneShotLatch();

/**
 * The toast text, in Zed's shape: "Could not install X, because y was not found."
 *
 * The binary comes from the structured field, never from re-parsing the prose —
 * that is what produced "because install was not found" before the field existed.
 */
export function toolchainNotificationFor(explanation: MissingServerExplanation): string | null {
  if (explanation.reason !== 'prerequisite-missing') return null;
  if (!explanation.prerequisiteBinary) return null;
  return `Could not install the ${explanation.label} language server ${explanation.server}, because ${explanation.prerequisiteBinary} was not found.`;
}

/** Support row for an extension, or undefined. Re-exported for the UI layer. */
export function supportFor(ext: string): LanguageSupport | undefined {
  return supportForExtension(ext);
}
