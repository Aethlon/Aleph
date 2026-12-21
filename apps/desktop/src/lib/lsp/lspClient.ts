import { invoke } from '@tauri-apps/api/core';
import { listen, UnlistenFn } from '@tauri-apps/api/event';
import { getLanguageRegistry, type LspServerConfig } from './languages';
import { explainMissingServer, type MissingServerExplanation } from './missing';
import { LSP_RESTART_STABLE_RESET_MS, nextRestartDelayMs } from './restartPolicy';
import { satisfiedPrerequisites } from './support';
import type { LspDiagnostic } from './lspStore';
import type { LspRange, LspTextEdit } from './workspaceEdit';

/** One row of `workspace/symbol`, flattened into what a list row can render. */
export interface WorkspaceSymbol {
  /** `resolveConfig`, as the server spelled it. */
  name: string;
  /** `containerName` — the enclosing type or namespace, '' when the server said none. */
  container: string;
  /** `file://` URI, the same encoding the document was announced with. */
  uri: string;
  /** 0-based line of the symbol's name (LSP), not of its enclosing range. */
  line: number;
  /** 0-based character of the symbol's name. */
  character: number;
}

/**
 * The position a code action was requested at, kept so the *same* range can be
 * asked for again at apply time.
 *
 * The backend keys `lsp_apply_code_action` on the last list it fetched for a
 * server, so an index from an earlier lightbulb — a second request, another
 * file — points at the wrong entry. Carrying the range is what lets the apply
 * re-fetch it and find the action by title instead (see `applyCodeActionByTitle`).
 */
export interface CodeActionRequest {
  uri: string;
  /** 0-based, LSP. */
  line: number;
  /** 0-based, LSP. */
  column: number;
  /** Markers at the position, for the servers that gate quickfixes on them. */
  diagnostics?: unknown[];
}

/**
 * A range-shaped refactoring request: the selection as a real range, plus what
 * counts as an acceptable answer.
 *
 * The kinds are matched on the Rust side (`lsp_apply_source_action`,
 * backend/src/code_actions.rs), which is where the choice and the apply have to
 * agree: one call produces both, so the action that was chosen is by
 * construction the action whose edits are returned.
 */
export interface SourceActionRangeRequest {
  uri: string;
  /** 0-based, LSP. */
  startLine: number;
  startCharacter: number;
  endLine: number;
  endCharacter: number;
  /** Exact kind, or a dotted prefix (`refactor.extract` matches `refactor.extract.function`). */
  kindPrefixes: readonly string[];
  /** Lowercase exact phrases, for the servers that answer with a bare `Command`. */
  titles: readonly string[];
  diagnostics?: readonly unknown[];
}

/**
 * What the server offered, and what running it produced.
 *
 * `edit` is the `WorkspaceEdit` *verbatim* — this method never edits a file and
 * never normalises the edit, because the caller pushes it into the model as one
 * undoable operation and a re-shaped edit would lose that.
 */
export interface SourceActionHit {
  title: string;
  /** '' for a bare `Command` action, which the spec allows to carry no kind. */
  kind: string;
  edit: unknown;
}

/**
 * Where a server is in the auto-restart state machine.
 *
 *  - `restarting` — a crash was seen and the backoff timer for the next attempt
 *    is running. Transient by construction, which is why it is its own value:
 *    the status strip shows progress for it rather than a failure.
 *  - `running` — a restart attempt came back up. A restarted process has an
 *    empty semantic-token cache, so every open document of that language must
 *    be asked again.
 *  - `failed` — the retry budget is spent. A real failure, and the only phase
 *    that earns a notification.
 */
export type LspRestartPhase = 'restarting' | 'running' | 'failed';

/** What one line of the semantic-token payload decodes to, in absolute terms. */
export interface SemanticTokenSpan {
  /** 0-based, LSP. */
  line: number;
  /** 0-based character offset, already resolved out of the delta encoding. */
  startChar: number;
  length: number;
  /** Resolved against the legend, so it is a theme key rather than a wire index. */
  tokenType: LspSemanticTokenType;
  /** Legend names, in bit order. Empty when the token carries no modifiers. */
  modifiers: string[];
}

/** The reply shape of `textDocument/semanticTokens/full`. */
export interface SemanticTokensResult {
  data: Uint32Array;
  /** The server's own id, or the model version when it sent none. */
  resultId: string;
}

// ── The LSP structures this client exchanges ──────────────────────────────
//
// Named so a signature can say what crosses it. Two rules keep these honest:
// nothing here re-shapes a payload, because a reply is handed on as the server
// spelled it (the caller pushes a `WorkspaceEdit` into the model as one undoable
// operation, and a re-shaped edit would lose that); and where the spec allows
// genuinely unrelated shapes for one field — `Hover.contents`, a command's
// `arguments`, `WorkspaceEdit.documentChanges` — the field stays `unknown` and
// the consumer narrows, because a union of those would only be widened again at
// the first call site.
//
// `LspRange` and `LspTextEdit` already exist in `./workspaceEdit` and
// `LspDiagnostic` in `./lspStore`; those are imported rather than redeclared, so
// a range means exactly one thing in this codebase.

/** `textDocument/publishDiagnostics`. */
export interface PublishDiagnosticsParams {
  uri: string;
  version?: number;
  diagnostics: LspDiagnostic[];
}

/** One entry of `textDocument/documentSymbol`: a nested, hierarchical symbol. */
export interface DocumentSymbol {
  name: string;
  detail?: string;
  /** LSP `SymbolKind`, a number; the surfaces map it to a label. */
  kind: number;
  range: LspRange;
  selectionRange: LspRange;
  children?: DocumentSymbol[];
}

/** One entry of `textDocument/references` and of a definition answer. */
export interface Location {
  uri: string;
  range: LspRange;
}

/**
 * The richer form of the same answer: the range is split into the whole symbol
 * and the name inside it, and `originSelectionRange` names where the request came
 * from — a range in ANOTHER file, which is never what a "go to definition" wants.
 */
export interface LocationLink {
  originSelectionRange?: LspRange;
  targetUri: string;
  targetRange: LspRange;
  targetSelectionRange: LspRange;
}

/** What a location-returning method can answer with. */
export type LocationAnswer = Location | LocationLink | Location[] | LocationLink[] | null;

/**
 * The flat, pre-3.17 symbol shape: a name, a kind and a location, with the
 * enclosing type or namespace as a string. Still what most servers answer
 * `workspace/symbol` with.
 */
export interface SymbolInformation {
  name: string;
  kind: number;
  location: Location;
  containerName?: string;
}

/** `textDocument/hover`. */
export interface Hover {
  /**
   * `MarkupContent | MarkedString | MarkedString[]` — the spec allows all three,
   * and every one of them arrives in the wild.
   */
  contents: unknown;
  range?: LspRange;
}

/** A completion the model may pick. */
export interface CompletionItem {
  label: string;
  kind?: number;
  detail?: string;
  documentation?: unknown;
  /** The server's own replacement, when it wants a specific range. */
  textEdit?: unknown;
  insertText?: string;
  insertTextFormat?: number;
  sortText?: string;
  filterText?: string;
  /** LSP `CompletionItemTag`: 1 = Deprecated. */
  tags?: number[];
  data?: unknown;
}

/** The `isIncomplete` wrapper a server may answer a completion request with. */
export interface CompletionList {
  isIncomplete: boolean;
  items: CompletionItem[];
}

/** Either completion spelling, as the spec allows both. */
export type CompletionAnswer = CompletionItem[] | CompletionList | null;

/** `textDocument/foldingRange`. */
export interface FoldingRange {
  startLine: number;
  endLine?: number;
  startCharacter?: number;
  endCharacter?: number;
  kind?: string;
}

/** One parameter of a `SignatureInformation`. */
export interface ParameterInformation {
  label: string | [number, number];
  documentation?: unknown;
}

/** One overload in a signature. */
export interface SignatureInformation {
  label: string;
  documentation?: unknown;
  parameters?: ParameterInformation[];
  activeParameter?: number;
}

/** `textDocument/signatureHelp`. */
export interface SignatureHelp {
  signatures: SignatureInformation[];
  activeSignature?: number | null;
  activeParameter?: number | null;
}

/** A command the client is asked to run, in LSP's shape. */
export interface LspCommand {
  title: string;
  command: string;
  arguments?: unknown[];
}

/**
 * `textDocument/codeAction`.
 *
 * `edit` is left `unknown` on purpose and is NOT resolved here: the index an
 * action is applied by is the backend's, so resolving it in the browser would
 * resolve a *different* list than the one the index names.
 */
export interface CodeAction {
  title: string;
  /** '' for a bare `Command` action, which the spec allows to carry no kind. */
  kind?: string;
  diagnostics?: LspDiagnostic[];
  isPreferred?: boolean;
  edit?: WorkspaceEdit;
  command?: LspCommand;
  data?: unknown;
}

/**
 * `WorkspaceEdit`: either the `changes` map or a `documentChanges` array, and
 * both are handed back untouched.
 */
export interface WorkspaceEdit {
  changes?: Record<string, LspTextEdit[]>;
  /** `TextDocumentEdit | CreateFile | RenameFile | DeleteFile`, kept opaque. */
  documentChanges?: unknown[];
}

/**
 * One `CallHierarchyItem` / `TypeHierarchyItem`.
 *
 * The two spec types are field-for-field identical, so one shape names both
 * rather than restating the same seven fields twice - and it is what makes the
 * six hierarchy methods interchangeable for the tree that holds their answers.
 *
 * `data` is carried rather than dropped because it is the server's own handle on
 * the item: `callHierarchy/incomingCalls` must be sent the item back verbatim or
 * a server with any internal state (rust-analyzer's `NavTarget`, tsserver's
 * `ScriptId`) answers about a symbol it no longer recognises.
 */
export interface HierarchySymbol {
  name: string;
  /** LSP `SymbolKind`, a number; the surfaces map it to a label. */
  kind: number;
  detail?: string;
  /** `file://` URI, the same encoding the document was announced with. */
  uri: string;
  /** The whole declaration. */
  range: LspRange;
  /** The name inside `range`, and the position a jump goes to. */
  selectionRange: LspRange;
  /** LSP `SymbolTag`: 1 = Deprecated. */
  tags?: number[];
  data?: unknown;
}

/** `textDocument/prepareCallHierarchy` answers with `CallHierarchyItem`s. */
export type CallHierarchyItem = HierarchySymbol;

/** `textDocument/prepareTypeHierarchy` answers with `TypeHierarchyItem`s. */
export type TypeHierarchyItem = HierarchySymbol;

/**
 * One caller of a symbol. `fromRanges` are the call SITES, in the caller's
 * file - which is why an incoming-call row is a `(symbol, range)` pair and not
 * a bare item.
 */
export interface CallHierarchyIncomingCall {
  from: CallHierarchyItem;
  fromRanges: LspRange[];
}

/** One callee of a symbol, with the call sites that reach it. */
export interface CallHierarchyOutgoingCall {
  to: CallHierarchyItem;
  fromRanges: LspRange[];
}

/**
 * What a server is KNOWN to be able to do, for one hierarchy family.
 *
 *  - `declared` — its `initialize` reply carried `callHierarchyProvider` /
 *    `typeHierarchyProvider`.
 *  - `missing` — a request actually failed the feature way. A VERDICT.
 *  - `unknown` — no server, or the reply said nothing yet.
 *
 * A server that declares nothing lands on `unknown`, not `missing`, and that is
 * the whole point of the three values. `probeCapabilities` reads whatever the
 * handshake has published by the time it runs, so a perfectly capable server
 * whose reply was not yet readable would be told "missing" forever if silence
 * counted as a verdict — which is exactly the trap `semanticUnsupported` avoids
 * for semantic tokens. Only a request that came back "method not found" is
 * allowed to suppress the next one.
 */
export type HierarchySupport = 'declared' | 'missing' | 'unknown';

/**
 * What one hierarchy request produced.
 *
 * A discriminated result rather than `T[] | null` because "the server answered
 * that there are none" and "this server cannot answer at all" are different
 * screens: one is a result, the other is the unsupported state, and a `null`
 * that meant both would let an unanswerable server render as an empty tree.
 *
 * `failed` is deliberately retryable and `unsupported` is not: a 30 s timeout
 * while gopls is still indexing must not be remembered as a missing feature.
 */
export type HierarchyAnswer<T> =
  | { readonly ok: true; readonly items: readonly T[] }
  | { readonly ok: false; readonly reason: 'unsupported' | 'failed' };

/** The `textDocument/formatting` options this client is willing to send. */
export interface FormattingOptions {
  tabSize: number;
  insertSpaces: boolean;
  trimTrailingWhitespace?: boolean;
  insertFinalNewline?: boolean;
}

/** The `{ server_id, … }` envelope every backend `lsp-*` event is wrapped in. */
interface LspEventBase {
  server_id: string;
}

/** `lsp-diagnostics`: a `textDocument/publishDiagnostics` the proxy forwarded. */
type LspDiagnosticsEvent = LspEventBase & { params: PublishDiagnosticsParams };

/** `lsp-log`: one line of a server's stderr, already split by the proxy. */
type LspLogEvent = LspEventBase & { message: string };

/**
 * `lsp-notification`: a `window/showMessage` and friends, relayed with the
 * method that named it, so the receiver can decide what it means.
 */
type LspNotificationEvent = LspEventBase & { method: string; params: unknown };

/** `lsp-did-save`: a file the server has open changed on disk. */
type LspSaveEvent = LspEventBase & { uri: string };

/** Per-language restart bookkeeping. Keyed by language id, not by extension. */
interface RestartState {
  /** Attempts already made since the last run that stayed up. */
  attempts: number;
  timer: ReturnType<typeof setTimeout> | null;
  /** Rearms the budget once a process has been up long enough to be trusted. */
  stableTimer: ReturnType<typeof setTimeout> | null;
  /** One notification per crash burst, Zed's `DID_SHOW_NOTIFICATION` latch. */
  fatalNotified: boolean;
}

/**
 * A document the client believes a language server should have open.
 *
 * Kept on the client rather than derived from monaco because two writers edit the
 * same document: the editor's debounce and `editorHarnessSync` (an agent write
 * landing in an open buffer). It is also the queue that makes a cold open work:
 * `didOpen` can arrive while the first `lsp_start` is still running, and a
 * server that starts after that must be told about the document it never saw.
 * `version` is the last one announced, so a replay is always strictly newer.
 */
interface OpenDocument {
  ext: string;
  languageId: string;
  text: string;
  version: number;
}

/**
 * LspClient manages communication with the Rust backend LSP proxy.
 * It handles starting/stopping servers, sending requests, and receiving notifications.
 *
 * The proxy owns the transport (JSON-RPC framing, the 30 s request budget, the
 * `initialize` handshake); this class owns everything above it: which server a
 * document belongs to, what the client claims it can do, and what happens when
 * a process dies. Nothing here edits a file — every operation that changes code
 * returns the server's `WorkspaceEdit` and lets the caller apply it.
 */
export class LspClient {
  private serverIds: Map<string, string> = new Map();
  private unlisteners: UnlistenFn[] = [];
  /** The project directory servers are started against; '' until one is known. */
  private workspaceRoot = '';
  /** `semanticTokensProvider` per server id, from the `lsp_list` capability probe. */
  private semanticSupport = new Map<string, boolean>();
  /**
   * `callHierarchyProvider` / `typeHierarchyProvider` per server id, from the
   * same probe. Declarations, not verdicts - see {@link callHierarchySupport}.
   */
  private callHierarchyDeclared = new Map<string, boolean>();
  private typeHierarchyDeclared = new Map<string, boolean>();
  /** `completionProvider.resolveProvider` per server id, from the same probe. */
  private completionResolveDeclared = new Map<string, boolean>();
  /**
   * Server ids whose hierarchy request failed the FEATURE way, i.e. answered
   * "method not found". Separate from the declaration for the reason
   * `semanticUnsupported` is separate from `semanticSupport`: only this is
   * allowed to suppress the next request, because only this will not change on
   * the next attempt.
   */
  private hierarchyUnsupported = new Set<string>();
  /**
   * Server ids that have already answered "I do not do semantic tokens".
   *
   * Separate from the capability probe on purpose: a probe that answered "no"
   * is a server that never had them, while an id in here is a server whose
   * *request* failed the feature way. Either way the answer must be asked for
   * once, not once per keystroke.
   */
  private semanticUnsupported = new Set<string>();
  private restartStates = new Map<string, RestartState>();
  /**
   * Starts that are still in flight, keyed by language id.
   *
   * Two callers ask for the same language in the same tick all the time: a
   * project prewarm walks the extensions while the first file of the language
   * mounts and `registerLspProviders` starts it. Without this join, each caller
   * ran its own `lsp_start`, the backend spawned two processes, and only the
   * last id was kept - so the other process could never be stopped.
   */
  private startPromises = new Map<string, Promise<string>>();
  /**
   * Bumped by every deliberate stop. A start captured an epoch and refuses to
   * adopt (or replays documents into) a server whose epoch moved while the
   * spawn was in flight - that is a process the user already asked to stop.
   */
  private serverEpoch = new Map<string, number>();
  private destroyed = false;
  /**
   * The active project's automatic-install policy.
   *
   * Set by `lspStore` from the resolved `lspAutoInstall` setting. It travels on
   * every `lsp_start` so the backend can refuse a cold start instead of
   * downloading a server the user opted out of. Explicit installs (Settings'
   * Install/Retry, the agent's explicit diagnostics request) never come through
   * here.
   */
  private autoInstallAllowed = true;

  /**
   * Every document announced to a language, even when no server was up yet.
   *
   * This is the cold-open fix: the editor's `didOpen` races `lsp_start` on first
   * use, and before this the notification was dropped, so the server answered
   * requests for a document it had never opened and pushed no diagnostics until
   * the user typed. The same map is replayed after a crash restart, whose new
   * process starts with an empty document table.
   */
  private openDocuments = new Map<string, OpenDocument>();
  /** `uri`s already announced to one server id, so a replay is never a duplicate. */
  private announcedToServer = new Map<string, Set<string>>();
  /**
   * Last document version announced per URI.
   *
   * LSP requires `didChange` versions to increase strictly, and there are two
   * writers: `MonacoEditor`'s own counter and `editorHarnessSync`'s
   * `model.getVersionId()`. If an agent write lands first, the editor's next
   * counter value can repeat (or move backwards from) what the harness just
   * sent, and a server that validates versions then drops the user's edit. This
   * map is the single monotonic sequence every notification goes through.
   */
  private documentVersions = new Map<string, number>();

  onDiagnostics?: (serverId: string, params: PublishDiagnosticsParams) => void;
  onLog?: (serverId: string, message: string) => void;
  onNotification?: (serverId: string, method: string, params: unknown) => void;
  onExit?: (serverId: string) => void;
  onError?: (error: string) => void;
  /**
   * "A language is about to be needed", asked immediately before every spawn.
   *
   * The single seam that covers both the project prewarm and a file being
   * opened, because both arrive through `startServer` — which is also what
   * covers the editor's own provider registration.
   */
  onBeforeStart?: (ext: string, languageId: string) => void;
  /**
   * A language that could not start at all — usually an uninstalled server, or
   * a toolchain it needs that is missing. The explanation is a value, not a
   * sentence, because the two cases need different treatments: a missing
   * toolchain is a setup fact the user can act on, and everything else is
   * already visible on the status surface.
   */
  onStartFailed?: (ext: string, explanation: MissingServerExplanation) => void;
  /**
   * The auto-restart lifecycle. Fired after `onExit`, so a phase always
   * overwrites the transient "stopped" an unexpected exit leaves behind.
   *
   * `exts` is every extension the language serves, because `.ts` and `.tsx` are
   * two rows in the status strip for one process.
   */
  onRestartPhase?: (exts: string[], phase: LspRestartPhase, serverId?: string) => void;
  /** Once per crash burst, when the retry budget is spent. */
  onFatalFailure?: (exts: string[], languageId: string) => void;
  /** A file the server has open changed on disk: its diagnostics and tokens are stale. */
  onDidSave?: (serverId: string, uri: string) => void;
  /** The server asked for a token refresh (`workspace/semanticTokens/refresh`). */
  onSemanticRefresh?: (serverId: string) => void;

  /**
   * Re-read the backend's complete registry into the frontend map.
   *
   * `lsp_list_servers` is the only command that knows every source: built-ins,
   * the extra table (PHP/Ruby/Vue/Svelte/shell), user entries and enabled
   * extensions. Registering from it is what makes the editor agree with the
   * Settings list; the old path registered `lsp_get_default_configs` and a
   * localStorage copy, so five built-in languages and every extension server
   * were visible in Settings but unknown to `startServer`.
   *
   * Public because enabling an extension at runtime must make its server
   * startable without a window reload.
   */
  async refreshConfigs(): Promise<void> {
    const registry = getLanguageRegistry();
    type RegistryRow = {
      name: string;
      language_id: string;
      command: string;
      args: string[];
      file_extensions: string[];
      initialization_options?: unknown;
      enabled: boolean;
    };
    const defaultRows = (configs: LspServerConfig[]): RegistryRow[] =>
      configs.map((cfg) => ({
        name: cfg.name,
        language_id: cfg.language_id,
        command: cfg.command,
        args: cfg.args,
        file_extensions: cfg.file_extensions,
        initialization_options: cfg.initialization_options,
        enabled: cfg.enabled,
      }));
    let rows: RegistryRow[] = [];
    // Only a real answer may withdraw a server. A backend without the command,
    // or a test double that answers `undefined`, must leave the registry alone
    // rather than wiping configs a caller registered itself.
    let authoritative = false;
    try {
      const listed = await invoke<RegistryRow[]>('lsp_list_servers', {
        dir: this.workspaceRoot || null,
      });
      if (Array.isArray(listed)) {
        rows = listed;
        authoritative = true;
      }
    } catch {
      // Older backend or a broken registry: fall back to the shipped table.
    }
    if (rows.length === 0) {
      try {
        const defaults = await invoke<LspServerConfig[]>('lsp_get_default_configs');
        rows = defaultRows(defaults);
      } catch {
        rows = [];
      }
      try {
        const extra = await invoke<LspServerConfig[]>('lsp_extra_configs');
        for (const cfg of defaultRows(extra)) {
          if (!rows.some((r) => r.language_id === cfg.language_id)) rows.push(cfg);
        }
      } catch {
        // The backend does not have the extra table; the shipped defaults are
        // still usable.
      }
      // Legacy local custom servers are only consulted when the backend list
      // could not be read. Keeping them in the normal path would duplicate the
      // user's `~/.haru/lsp.json` entries under a second source of truth.
      try {
        const stored = localStorage.getItem('haru-lsp-custom-servers');
        if (stored) {
          const custom: LspServerConfig[] = JSON.parse(stored);
          for (const cfg of defaultRows(custom)) {
            if (!rows.some((r) => r.language_id === cfg.language_id)) rows.push(cfg);
          }
        }
      } catch {
        // A corrupt legacy blob must not take the editor down.
      }
    }

    if (rows.length > 0) authoritative = true;
    const activeLanguages = new Set<string>();
    for (const row of rows) {
      if (!row.enabled || !row.language_id || !row.command) continue;
      activeLanguages.add(row.language_id);
      registry.register({
        name: row.name,
        language_id: row.language_id,
        command: row.command,
        args: Array.isArray(row.args) ? row.args : [],
        file_extensions: Array.isArray(row.file_extensions) ? row.file_extensions : [],
        initialization_options:
          (row.initialization_options as Record<string, unknown> | undefined) ?? undefined,
        enabled: true,
      });
    }
    // A disabled extension or a removed user entry must stop routing files to
    // a server that no longer exists. `register` only adds/overwrites; without
    // this sweep the old language would keep winning until a window reload.
    if (authoritative) {
      for (const cfg of registry.getAllConfigs()) {
        if (!activeLanguages.has(cfg.language_id)) registry.unregister(cfg.language_id);
      }
    }
  }

  async init(): Promise<void> {
    // A second init would attach a second copy of every backend listener, so
    // each diagnostic and log line would be delivered twice.
    if (this.unlisteners.length > 0) return;
    await this.refreshConfigs();

    // Set up event listeners
    const unsubDiag = await listen<LspDiagnosticsEvent>('lsp-diagnostics', (event) => {
      this.onDiagnostics?.(event.payload.server_id, event.payload.params);
    });
    this.unlisteners.push(unsubDiag);

    const unsubLog = await listen<LspLogEvent>('lsp-log', (event) => {
      this.onLog?.(event.payload.server_id, event.payload.message);
    });
    this.unlisteners.push(unsubLog);

    const unsubNotif = await listen<LspNotificationEvent>('lsp-notification', (event) => {
      this.onNotification?.(event.payload.server_id, event.payload.method, event.payload.params);
    });
    this.unlisteners.push(unsubNotif);

    // An exit is not a failure: the restart machine decides whether it becomes
    // one, so this only reports the stop and then hands over.
    const unsubExit = await listen<LspEventBase>('lsp-exited', (event) => {
      this.handleExit(event.payload.server_id as string);
    });
    this.unlisteners.push(unsubExit);

    // The backend already sent `textDocument/didSave` server-side; this is the
    // signal that whatever the server derived from that file is now stale.
    const unsubSave = await listen<LspSaveEvent>('lsp-did-save', (event) => {
      this.onDidSave?.(event.payload.server_id, event.payload.uri);
    });
    this.unlisteners.push(unsubSave);

    // `workspace/semanticTokens/refresh`, which is why the client declares
    // `refreshSupport`. Without this the editor keeps a token set for a document
    // the server has already re-analysed.
    const unsubRefresh = await listen<LspEventBase>('lsp-semantic-refresh', (event) => {
      this.onSemanticRefresh?.(event.payload.server_id);
    });
    this.unlisteners.push(unsubRefresh);

  }

  destroy(): void {
    this.destroyed = true;
    // Stop all servers
    for (const [ext] of this.serverIds) {
      this.stopServer(ext).catch(() => {});
    }
    // Timers first: a pending restart would spawn a process nobody is tracking.
    for (const state of this.restartStates.values()) {
      if (state.timer) clearTimeout(state.timer);
      if (state.stableTimer) clearTimeout(state.stableTimer);
      state.timer = null;
      state.stableTimer = null;
    }
    this.restartStates.clear();
    this.startPromises.clear();
    for (const unsub of this.unlisteners) {
      unsub();
    }
    this.unlisteners = [];
    this.serverIds.clear();
    this.semanticSupport.clear();
    this.semanticUnsupported.clear();
    this.callHierarchyDeclared.clear();
    this.typeHierarchyDeclared.clear();
    this.completionResolveDeclared.clear();
    this.hierarchyUnsupported.clear();
    this.openDocuments.clear();
    this.announcedToServer.clear();
    this.documentVersions.clear();
    // Stop the backend's project watcher too. It is keyed by directory and would
    // otherwise outlive the session, syncing files for a project that is closed.
    const watched = this.workspaceRoot;
    if (watched) {
      void invoke('lsp_unwatch_dir', { dir: watched }).catch(() => {});
    }
  }

  async startServer(ext: string, rootUri?: string): Promise<string> {
    const cfg = getLanguageRegistry().getConfigForExtension(ext);
    if (!cfg) {
      // A data file, not a language: the explanation says so on purpose (there
      // is no server ecosystem to be missing), and it is still handed over so
      // the caller can decide to render nothing.
      const explanation = explainMissingServer(ext);
      this.onStartFailed?.(ext, explanation);
      throw new Error(`No LSP config found for extension: ${ext}`);
    }

    // The active project. Passed to the spawn because a server initialised
    // without it falls back to single-file mode, which is why tsconfig.json and
    // Cargo.toml were never found and project-wide queries were dead.
    const root = rootUri?.trim();
    if (root) this.workspaceRoot = root;

    // "A language is about to be needed" — asked on every call, including the
    // ones that find a server already running, because the answer is about the
    // *language* and not about the process: a server that came up before its
    // binary finished installing is exactly the case this exists for.
    //
    // Dispatched rather than called inline, and that is load-bearing. The
    // listener decides whether to install, and its decision is guarded against
    // re-entry; a start reached *from* a detection would otherwise land in the
    // middle of that detection, be told "someone else is already asking", and
    // this call would get no install decision at all. One turn of the microtask
    // queue puts the ask alongside the rest of this start's own work instead,
    // and keeps the (possibly multi-minute) answer off the spawn's path.
    void Promise.resolve().then(() => this.onBeforeStart?.(ext, cfg.language_id));

    // Check if already running
    const existing = this.serverIds.get(ext);
    if (existing) return existing;

    // Join an in-flight start for this language instead of spawning a second
    // process. Keyed by language, not extension, because `.ts` and `.tsx` are
    // one server - and the alias mapping happens when the start resolves.
    const inFlight = this.startPromises.get(cfg.language_id);
    if (inFlight) return inFlight;
    const epoch = this.serverEpoch.get(cfg.language_id) ?? 0;
    const start = this.startServerOnce(ext, cfg, epoch).finally(() => {
      if (this.startPromises.get(cfg.language_id) === start) {
        this.startPromises.delete(cfg.language_id);
      }
    });
    this.startPromises.set(cfg.language_id, start);
    return start;
  }

  /** The body of {@link startServer}, run once per language per attempt. */
  private async startServerOnce(ext: string, cfg: LspServerConfig, epoch: number): Promise<string> {
    const requestedRoot = this.workspaceRoot;
    let serverId: string;
    try {
      serverId = await invoke('lsp_start', {
        config: cfg,
        rootUri: requestedRoot || null,
        allowInstall: this.autoInstallAllowed,
      });
    } catch (e) {
      // A server that would not start is the one case where the reason has to
      // survive: "not installed" and "installed and broken" need different
      // sentences, and only the rejection tells them apart. The prerequisite
      // probe is passed so the explanation can tell a missing toolchain from one
      // that is simply present.
      this.onStartFailed?.(
        ext,
        explainMissingServer(ext, errorText(e), satisfiedPrerequisites()),
      );
      throw e;
    }
    // A stop (project switch, user toggle, destroy) may have run while the
    // spawn was in flight. Adopting the process now would resurrect a server
    // nobody is tracking, so it is stopped instead.
    if (
      this.destroyed ||
      requestedRoot !== this.workspaceRoot ||
      (this.serverEpoch.get(cfg.language_id) ?? 0) !== epoch
    ) {
      try {
        await invoke('lsp_stop', { serverId });
      } catch {
        /* the caller's switch already owns the teardown */
      }
      throw new Error('LSP server was stopped during startup');
    }
    this.serverIds.set(ext, serverId);
    // One process serves every extension of a language (`.ts` and `.tsx` are one
    // tsserver). Mapping the whole alias set here is what makes a `.tsx` opened
    // after a `.ts` reach the server instead of being dropped by the per-extension
    // lookup, and it keeps `startServer` from asking the backend for a second
    // process for the same language.
    for (const alias of getLanguageRegistry().getConfig(cfg.language_id)?.file_extensions ?? []) {
      this.serverIds.set(alias, serverId);
    }
    // It came up, so whatever it was part of is over: the retry budget and the
    // notification latch are rearmed once it has stayed up long enough.
    this.noteStable(cfg.language_id);
    await this.probeCapabilities(serverId);

    // Open any files already tracked for this server. This is the other half of
    // the cold-open race: a `didOpen` that arrived while this start was in
    // flight was recorded rather than dropped, and it is announced here. The
    // same replay runs after a crash restart, whose process has an empty
    // document table no matter what the editor still has open.
    await this.announceOpenDocuments(cfg.language_id, serverId);
    return serverId;
  }

  async stopServer(ext: string): Promise<void> {
    const serverId = this.serverIds.get(ext);
    // A deliberate stop is not a crash: cancel the restart this extension was
    // about to get, or a project switch would spawn the old project's servers.
    const languageId = this.getLanguageId(ext);
    // Also cancels a start still in flight for this language: when its spawn
    // resolves it sees the moved epoch and stops the process instead of
    // adopting it.
    this.serverEpoch.set(languageId, (this.serverEpoch.get(languageId) ?? 0) + 1);
    const state = this.restartStates.get(languageId);
    if (state?.timer) clearTimeout(state.timer);
    if (state?.stableTimer) clearTimeout(state.stableTimer);
    this.restartStates.delete(languageId);
    if (!serverId) return;
    try {
      await invoke('lsp_stop', { serverId });
    } catch { /* ignore */ }
    for (const alias of this.extsForServerId(serverId)) this.serverIds.delete(alias);
    this.semanticSupport.delete(serverId);
    this.semanticUnsupported.delete(serverId);
    this.callHierarchyDeclared.delete(serverId);
    this.typeHierarchyDeclared.delete(serverId);
    this.completionResolveDeclared.delete(serverId);
    this.hierarchyUnsupported.delete(serverId);
    this.announcedToServer.delete(serverId);
  }

  /** The project directory servers are started against; '' before one is known. */
  getWorkspaceRoot(): string {
    return this.workspaceRoot;
  }

  /**
   * Set the automatic-install policy for the active project.
   *
   * The client keeps it for `lsp_start`; the backend also gets it through
   * `lsp_set_auto_install_allowed` so internal start paths (`check_diagnostics`,
   * `lsp_sync_file`, a watcher-initiated start) obey the same decision.
   *
   * `root` is for an ephemeral worktree project: the value is resolved from the
   * base project, but the backend entry is registered under the checkout root so
   * managed starts inside the worktree obey it. That call does **not** touch the
   * base project's entry or the process default. Without `root` this keeps the
   * original global-default contract. A backend without the command keeps the
   * per-start argument, which is enough for the editor path; the failure is
   * swallowed.
   */
  setAutoInstallAllowed(allowed: boolean, root?: string): void {
    this.autoInstallAllowed = allowed;
    try {
      const args = root ? { allowed, root } : { allowed };
      // `Promise.resolve` also covers a test double that answers synchronously.
      void Promise.resolve(invoke('lsp_set_auto_install_allowed', args)).catch(() => {});
    } catch {
      // A backend without the command keeps the per-start argument.
    }
  }

  /**
   * Move the client onto `dir`, discarding everything learned about the previous
   * one.
   *
   * Deliberately does *not* stop anything: only a project switch (or a retry)
   * may tear a server down, and that caller's decision — the prewarm stops each
   * extension first, so an index run finishing cannot take the servers with it.
   * What is dropped is the per-process state, all of which describes the old
   * project: which servers had semantic tokens, and which had already said they
   * never will.
   */
  async setWorkspaceRoot(dir: string): Promise<void> {
    const next = dir.trim();
    if (!next || next === this.workspaceRoot) return;
    const previous = this.workspaceRoot;
    this.workspaceRoot = next;
    // The watcher is keyed by directory. Left behind, it keeps syncing files for
    // a project nobody has open (and holding a recursive OS watch) until the
    // process exits; stopping it here is what makes a project switch a switch.
    if (previous) {
      try {
        await invoke('lsp_unwatch_dir', { dir: previous });
      } catch {
        // Older backend: there is no watcher to stop.
      }
    }
    // Documents belong to the project that opened them. Replaying the old
    // project's URIs into the new project's server would announce files the
    // server is not scoped to (and the editor has closed or is about to).
    this.openDocuments.clear();
    this.announcedToServer.clear();
    this.documentVersions.clear();
    for (const state of this.restartStates.values()) {
      if (state.timer) clearTimeout(state.timer);
      if (state.stableTimer) clearTimeout(state.stableTimer);
    }
    this.restartStates.clear();
    this.semanticSupport.clear();
    this.semanticUnsupported.clear();
    this.callHierarchyDeclared.clear();
    this.typeHierarchyDeclared.clear();
    this.completionResolveDeclared.clear();
    this.hierarchyUnsupported.clear();
  }

  /**
   * Tell every running server which workspace it is in.
   *
   * A server started before the root was known is in single-file mode, and no
   * request will make it project-aware — only a workspace-folder change will.
   * One call per server, after the prewarm has decided who is running, which is
   * why it is a separate step from `startServer` rather than part of the spawn.
   *
   * The previous folder is reported as removed when it differs, so a server that
   * *did* know a root drops it instead of indexing two projects at once.
   */
  async watchWorkspace(dir: string): Promise<void> {
    const next = dir.trim() || this.workspaceRoot;
    if (!next) return;
    const previous = this.workspaceRoot;
    this.workspaceRoot = next;
    // The backend watcher is what makes an on-disk edit reach a running server:
    // an agent's write, a save from another tool, a `git checkout`. Without it
    // the only paths into `sync_file` are the editor's own didChange and an
    // explicit `check_diagnostics`, so a native harness edit left diagnostics
    // and semantic tokens describing the previous text. Started here rather than
    // at startup because it needs the project root; `watch_dir_inner` is
    // idempotent per directory.
    try {
      await invoke('lsp_watch_dir', { dir: next });
    } catch {
      // A backend without the command still has the editor/user paths.
    }
    if (previous && previous !== next) {
      try {
        await invoke('lsp_unwatch_dir', { dir: previous });
      } catch {
        // Nothing to stop.
      }
    }
    const added = [{ uri: folderUri(next), name: folderName(next) }];
    const removed =
      previous && previous !== next ? [{ uri: folderUri(previous), name: folderName(previous) }] : [];
    for (const ext of [...this.serverIds.keys()]) {
      await this.sendNotification(ext, 'workspace/didChangeWorkspaceFolders', {
        event: { added, removed },
      });
    }
  }

  /**
   * Send a notification. `params` is whatever the method declares, so it stays
   * `unknown` here and is the *caller* that knows the shape — which is why every
   * `did*` method below builds its own params object rather than passing one in.
   */
  async sendNotification(ext: string, method: string, params: unknown): Promise<void> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return;
    try {
      await invoke('lsp_send_notification', { serverId, method, params });
    } catch (e) {
      this.onError?.(String(e));
    }
  }

  /**
   * Send a request and resolve with the server's answer.
   *
   * `T` names what the method is specified to answer, so the call site carries
   * the shape and this stays the transport. It defaults to `unknown` for the
   * callers that are genuinely fishing — `textDocument/inlayHint`, a capability
   * probe — and those narrow before they use a field.
   */
  async sendRequest<T = unknown>(ext: string, method: string, params: unknown): Promise<T> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) throw new Error(`No LSP server for extension: ${ext}`);
    return invoke<T>('lsp_send_request', { serverId, method, params });
  }

  /** {@link sendRequest}, or `null` when the server did not answer at all. */
  async sendSafeRequest<T = unknown>(ext: string, method: string, params: unknown): Promise<T | null> {
    try {
      return await this.sendRequest<T>(ext, method, params);
    } catch {
      return null;
    }
  }

  // ── High-level LSP textDocument operations ──

  async didOpen(ext: string, uri: string, text: string, version: number = 1): Promise<void> {
    const languageId = this.getLanguageId(ext);
    const announced = this.nextDocumentVersion(uri, version);
    this.openDocuments.set(uri, { ext, languageId, text, version: announced });
    const serverId = this.serverIds.get(ext);
    // No server yet. The start that `registerLspProviders` already kicked off
    // (or the install that follows it) announces this document when it comes up;
    // dropping the notification here is what left the first file of a language
    // invisible to its own server.
    if (!serverId) return;
    // A second didOpen for a URI the server already has open is a protocol
    // violation, and a close/reopen race can produce exactly that. The document
    // state is already updated above, so the honest notification is the change.
    if (this.announcedToServer.get(serverId)?.has(uri)) {
      await this.sendNotification(ext, 'textDocument/didChange', {
        textDocument: { uri, version: announced },
        contentChanges: [{ text }],
      });
      return;
    }
    try {
      await this.notifyServer(serverId, 'textDocument/didOpen', {
        textDocument: { uri, languageId, version: announced, text },
      });
      this.markAnnounced(serverId, uri);
    } catch (e) {
      this.onError?.(String(e));
    }
  }

  async didChange(ext: string, uri: string, text: string, version: number): Promise<void> {
    // Two writers share one document (`MonacoEditor` and `editorHarnessSync`),
    // with unrelated version sequences. The client owns the one the server sees,
    // so it can never receive a version it has already been given.
    const announced = this.nextDocumentVersion(uri, version);
    const current = this.openDocuments.get(uri);
    if (current) {
      current.text = text;
      current.version = announced;
    } else {
      this.openDocuments.set(uri, {
        ext,
        languageId: this.getLanguageId(ext),
        text,
        version: announced,
      });
    }
    await this.sendNotification(ext, 'textDocument/didChange', {
      textDocument: { uri, version: announced },
      contentChanges: [{ text }],
    });
  }

  async didClose(ext: string, uri: string): Promise<void> {
    this.openDocuments.delete(uri);
    this.documentVersions.delete(uri);
    for (const announced of this.announcedToServer.values()) announced.delete(uri);
    await this.sendNotification(ext, 'textDocument/didClose', {
      textDocument: { uri },
    });
  }

  /** The next version to announce: never a repeat, never backwards. */
  private nextDocumentVersion(uri: string, requested: number): number {
    const last = this.documentVersions.get(uri) ?? 0;
    const next = Math.max(requested, last + 1);
    this.documentVersions.set(uri, next);
    return next;
  }

  private markAnnounced(serverId: string, uri: string): void {
    let announced = this.announcedToServer.get(serverId);
    if (!announced) {
      announced = new Set();
      this.announcedToServer.set(serverId, announced);
    }
    announced.add(uri);
  }

  /**
   * Announce every open document of a language to a server that just started.
   *
   * Called from `startServer` for both a cold first start and a crash restart.
   * The latter is indistinguishable from the server's point of view — a fresh
   * process has no documents open — and before this replay a restarted tsserver
   * received `didChange` for documents it had never been told about, which is a
   * protocol violation and, in practice, diagnostics that never came back.
   */
  private async announceOpenDocuments(languageId: string, serverId: string): Promise<void> {
    for (const [uri, document] of [...this.openDocuments]) {
      // `document.languageId` was read when the file opened, which can be before
      // the registry finished loading. Re-deriving the owner from the extension
      // is what keeps a document queued under its bare extension ("ts") from
      // missing the replay for "typescript".
      const owner = this.getLanguageId(document.ext);
      if (document.languageId !== languageId && owner !== languageId) continue;
      if (this.announcedToServer.get(serverId)?.has(uri)) continue;
      const version = this.nextDocumentVersion(uri, document.version + 1);
      try {
        await this.notifyServer(serverId, 'textDocument/didOpen', {
          textDocument: {
            uri,
            languageId: document.languageId === languageId ? document.languageId : owner,
            version,
            text: document.text,
          },
        });
        document.version = version;
        this.markAnnounced(serverId, uri);
      } catch (e) {
        // The process died again mid-replay. Leave the rest queued for the next
        // start instead of walking a dead pipe.
        this.onError?.(String(e));
        break;
      }
    }
  }

  /** One notification addressed to a known server id, bypassing the ext lookup. */
  private async notifyServer(serverId: string, method: string, params: unknown): Promise<void> {
    await invoke('lsp_send_notification', { serverId, method, params });
  }

  async getCompletions(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<CompletionAnswer> {
    return this.sendSafeRequest<CompletionAnswer>(ext, 'textDocument/completion', {
      textDocument: { uri },
      position: { line, character: column },
      context: { triggerKind: 1 },
    });
  }

  /**
   * `completionItem/resolve` — documentation and deferred edits a server only
   * computes once the user highlights an item. The raw LSP item travels in
   * monaco's `data`; a server without resolve answers null and the item is
   * shown exactly as it arrived.
   */
  async resolveCompletionItem(ext: string, item: unknown): Promise<CompletionItem | null> {
    return this.sendSafeRequest<CompletionItem>(ext, 'completionItem/resolve', item);
  }

  async getHover(ext: string, uri: string, line: number, column: number): Promise<Hover | null> {
    return this.sendSafeRequest<Hover>(ext, 'textDocument/hover', {
      textDocument: { uri },
      position: { line, character: column },
    });
  }

  async getDefinition(ext: string, uri: string, line: number, column: number): Promise<LocationAnswer> {
    return this.sendSafeRequest<LocationAnswer>(ext, 'textDocument/definition', {
      textDocument: { uri },
      position: { line, character: column },
    });
  }

  async getReferences(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<Location[] | LocationLink[] | null> {
    return this.sendSafeRequest<Location[] | LocationLink[]>(ext, 'textDocument/references', {
      textDocument: { uri },
      position: { line, character: column },
    });
  }

  /**
   * Declaration, type definition and implementation.
   *
   * All three are declared as client capabilities and wired to monaco's
   * providers; without them a server that implements all three had no way to
   * answer from this editor. `sendSafeRequest` rather than a dedicated command:
   * a server that does not implement one answers "method not found", which is
   * the same answer as "not here", and neither is worth an error path.
   */
  async getDeclaration(ext: string, uri: string, line: number, column: number): Promise<unknown> {
    return this.atPosition('textDocument/declaration', ext, uri, line, column);
  }

  async getTypeDefinition(ext: string, uri: string, line: number, column: number): Promise<unknown> {
    return this.atPosition('textDocument/typeDefinition', ext, uri, line, column);
  }

  async getImplementation(ext: string, uri: string, line: number, column: number): Promise<unknown> {
    return this.atPosition('textDocument/implementation', ext, uri, line, column);
  }

  /**
   * Occurrence highlighting from the server, instead of word matching.
   *
   * Normalised to an array because that is all the provider can use, and an
   * absent answer must be indistinguishable from an empty document rather than
   * something it has to type-check around.
   */
  async getDocumentHighlight(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<unknown[]> {
    const raw = await this.atPosition('textDocument/documentHighlight', ext, uri, line, column);
    return Array.isArray(raw) ? raw : [];
  }

  /**
   * Server-computed folding: import blocks, doc-comment runs, regions.
   *
   * `lineCount` is the model's, and a range that starts past its last line folds
   * nothing monaco can show — one stale line of it is enough to produce a
   * collapsed gutter arrow that folds nothing when it is clicked.
   */
  async getFoldingRanges(ext: string, uri: string, lineCount: number): Promise<unknown[]> {
    const raw = await this.sendSafeRequest<FoldingRange[]>(ext, 'textDocument/foldingRange', {
      textDocument: { uri },
    });
    if (!Array.isArray(raw)) return [];
    return raw.filter((range) => {
      const start = asNumber(asRecord(range)?.start);
      return start === undefined || start < lineCount;
    });
  }

  async getDocumentSymbols(
    ext: string,
    uri: string,
  ): Promise<DocumentSymbol[] | SymbolInformation[] | null> {
    return this.sendSafeRequest<DocumentSymbol[] | SymbolInformation[]>(
      ext,
      'textDocument/documentSymbol',
      { textDocument: { uri } },
    );
  }

  async getFormatting(ext: string, uri: string): Promise<LspTextEdit[] | null> {
    return this.sendSafeRequest<LspTextEdit[]>(ext, 'textDocument/formatting', {
      textDocument: { uri },
      options: { tabSize: 2, insertSpaces: true },
    });
  }

  async getRename(
    ext: string,
    uri: string,
    line: number,
    column: number,
    newName: string,
  ): Promise<WorkspaceEdit | null> {
    return this.sendSafeRequest<WorkspaceEdit>(ext, 'textDocument/rename', {
      textDocument: { uri },
      position: { line, character: column },
      newName,
    });
  }

  // ── Call and type hierarchy ──

  /**
   * What this server is KNOWN to be able to do, for the call-hierarchy family.
   *
   * `missing` here means a request came back "method not found", and that is the
   * only thing that suppresses the next one - see {@link HierarchySupport} for
   * why a server that merely declared nothing is `unknown` rather than `missing`.
   */
  callHierarchySupport(ext: string): HierarchySupport {
    return this.hierarchySupportFor(ext, this.callHierarchyDeclared);
  }

  /** {@link callHierarchySupport}, for `typeHierarchyProvider`. */
  typeHierarchySupport(ext: string): HierarchySupport {
    return this.hierarchySupportFor(ext, this.typeHierarchyDeclared);
  }

  /**
   * Whether `completionItem/resolve` is worth asking.
   *
   * A server that puts `data` on an item is telling us it has something to
   * resolve, but the capability probe can run before the initialize reply is
   * readable. Unknown therefore means "try", not "no"; only a positive
   * `resolveProvider: false` suppresses the round trip.
   */
  completionResolveSupport(ext: string): boolean {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return false;
    return this.completionResolveDeclared.get(serverId) !== false;
  }

  private hierarchySupportFor(ext: string, declared: Map<string, boolean>): HierarchySupport {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return 'unknown';
    if (this.hierarchyUnsupported.has(serverId)) return 'missing';
    return declared.get(serverId) === true ? 'declared' : 'unknown';
  }

  /**
   * `textDocument/prepareCallHierarchy` - the item under a position.
   *
   * The spec allows `null` for "no symbol here" and a server that does not
   * implement the method answers `null` too, which is why this is a
   * discriminated result rather than a nullable array: the panel has to be able
   * to say "there is nothing under the caret" and "this server has no call
   * hierarchy" without the two being the same value.
   */
  async prepareCallHierarchy(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<HierarchyAnswer<CallHierarchyItem>> {
    return this.hierarchyRequest<CallHierarchyItem>(
      ext,
      'textDocument/prepareCallHierarchy',
      { textDocument: { uri }, position: { line, character: column } },
    );
  }

  /** `callHierarchy/incomingCalls` - who calls this symbol. */
  async callHierarchyIncomingCalls(
    ext: string,
    item: CallHierarchyItem,
  ): Promise<HierarchyAnswer<CallHierarchyIncomingCall>> {
    return this.hierarchyEdges<CallHierarchyIncomingCall>(
      ext,
      'callHierarchy/incomingCalls',
      item,
      'from',
    );
  }

  /** `callHierarchy/outgoingCalls` - what this symbol calls. */
  async callHierarchyOutgoingCalls(
    ext: string,
    item: CallHierarchyItem,
  ): Promise<HierarchyAnswer<CallHierarchyOutgoingCall>> {
    return this.hierarchyEdges<CallHierarchyOutgoingCall>(ext, 'callHierarchy/outgoingCalls', item, 'to');
  }

  /** `textDocument/prepareTypeHierarchy` - the type under a position. */
  async prepareTypeHierarchy(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<HierarchyAnswer<TypeHierarchyItem>> {
    return this.hierarchyRequest<TypeHierarchyItem>(
      ext,
      'textDocument/prepareTypeHierarchy',
      { textDocument: { uri }, position: { line, character: column } },
    );
  }

  /** `typeHierarchy/supertypes` - what this type extends or implements. */
  async typeHierarchySupertypes(
    ext: string,
    item: TypeHierarchyItem,
  ): Promise<HierarchyAnswer<TypeHierarchyItem>> {
    return this.hierarchyRequest<TypeHierarchyItem>(ext, 'typeHierarchy/supertypes', { item });
  }

  /** `typeHierarchy/subtypes` - what extends or implements this type. */
  async typeHierarchySubtypes(
    ext: string,
    item: TypeHierarchyItem,
  ): Promise<HierarchyAnswer<TypeHierarchyItem>> {
    return this.hierarchyRequest<TypeHierarchyItem>(ext, 'typeHierarchy/subtypes', { item });
  }

  /**
   * One hierarchy request, shaped and classified.
   *
   * A non-array answer is not treated as "nothing found": it is the answer a
   * server that does not implement the method produces, so it is remembered and
   * reported as `unsupported` rather than as an empty list the panel would render
   * as "no callers".
   */
  private async hierarchyRequest<T>(
    ext: string,
    method: string,
    params: unknown,
  ): Promise<HierarchyAnswer<T>> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return { ok: false, reason: 'failed' };
    if (this.hierarchyUnsupported.has(serverId)) return { ok: false, reason: 'unsupported' };
    try {
      const raw = await this.sendRequest(ext, method, params);
      if (raw !== null && raw !== undefined && !Array.isArray(raw)) {
        this.hierarchyUnsupported.add(serverId);
        return { ok: false, reason: 'unsupported' };
      }
      return { ok: true, items: Array.isArray(raw) ? (raw as T[]) : [] };
    } catch (e) {
      if (isMissingFeature(errorText(e))) {
        this.hierarchyUnsupported.add(serverId);
        return { ok: false, reason: 'unsupported' };
      }
      return { ok: false, reason: 'failed' };
    }
  }

  /**
   * The edge shape both call-hierarchy directions share: an item under `field`
   * plus the ranges it was reached at. `fromRanges` is what makes a caller row
   * worth showing - the call site line, not just the caller's name - and it is
   * also the field a couple of servers spell `from_ranges`.
   */
  private async hierarchyEdges<T>(
    ext: string,
    method: string,
    item: CallHierarchyItem,
    field: 'from' | 'to',
  ): Promise<HierarchyAnswer<T>> {
    const answer = await this.hierarchyRequest<Record<string, unknown>>(
      ext,
      method,
      { item: item as unknown as Record<string, unknown> },
    );
    if (!answer.ok) return answer;
    const items: T[] = [];
    for (const raw of answer.items) {
      const record = asRecord(raw);
      if (!record) continue;
      const symbol = asRecord(record[field]);
      if (!symbol) continue;
      const ranges = record.fromRanges ?? record.from_ranges;
      items.push({ [field]: symbol, fromRanges: asRangeList(ranges) } as unknown as T);
    }
    return { ok: true, items };
  }

  async getSignatureHelp(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<SignatureHelp | null> {
    return this.sendSafeRequest<SignatureHelp>(ext, 'textDocument/signatureHelp', {
      textDocument: { uri },
      position: { line, character: column },
    });
  }

  // ── Enhanced Zed-derived LSP operations ──

  /**
   * The actions on offer at a position.
   *
   * `diagnostics` is the markers at that position, forwarded verbatim: it is the
   * same bag `CodeActionRequest.diagnostics` carries, and not every caller can
   * produce a typed `LspDiagnostic[]` for it — the servers that gate quickfixes on
   * the markers are the reason it is sent at all, so nothing here inspects it.
   */
  async getCodeActions(
    ext: string,
    uri: string,
    line: number,
    column: number,
    diagnostics: readonly unknown[],
  ): Promise<CodeAction[]> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return [];
    try {
      return await invoke<CodeAction[]>('lsp_code_actions', { serverId, uri, line, character: column, diagnostics });
    } catch {
      return [];
    }
  }

  async applyCodeAction(ext: string, actionIndex: number): Promise<WorkspaceEdit | null> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return null;
    try {
      return await invoke<WorkspaceEdit>('lsp_apply_code_action', { serverId, actionIndex });
    } catch {
      return null;
    }
  }

  /**
   * Apply the action at `actionIndex` — but re-ask for the same range first and
   * find it by title, because the index alone is not an identity.
   *
   * `lsp_apply_code_action` resolves the index against the list the backend
   * fetched *last* for that server, so an index captured by an earlier lightbulb
   * (a second request, another file) points at whatever the server has offered
   * since. The re-fetch is what makes the title unambiguous; the stale index is
   * used only when the server no longer offers the action at all, which is the
   * one case where the backend's cached list is still the best answer it has.
   *
   * Returns the `WorkspaceEdit` and applies nothing — the caller pushes it into
   * the model, so a rename-shaped action stays one undo step.
   */
  async applyCodeActionByTitle(
    ext: string,
    actionIndex: number,
    title: string,
    request?: CodeActionRequest | null,
  ): Promise<unknown> {
    let index = actionIndex;
    if (request?.uri) {
      const actions = await this.getCodeActions(
        ext,
        request.uri,
        request.line,
        request.column,
        request.diagnostics ?? [],
      );
      const wanted = normalizeTitle(title);
      const found = actions.findIndex((action) => normalizeTitle(asText(asRecord(action)?.title)) === wanted);
      if (found >= 0) index = found;
    }
    return this.applyCodeAction(ext, index);
  }

  /**
   * Run a range-shaped refactoring: `lsp_apply_source_action` sends the real
   * selection, picks the first action matching a requested kind or title, and
   * applies it — all in one call, so the chosen action and the returned edits
   * cannot disagree the way a re-fetched list can.
   *
   * `lsp_code_actions` cannot express this: it builds a zero-width range, which
   * is right for a lightbulb at a cursor and exactly what rust-analyzer needs to
   * refuse an extract.
   *
   * Never edits a file. The `WorkspaceEdit` comes back for the caller to push as
   * one undoable operation, and `null` means the server offered nothing matching
   * — which is not a failure and must not be reported as one.
   */
  async applySourceAction(ext: string, request: SourceActionRangeRequest): Promise<SourceActionHit | null> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return null;
    try {
      const result = await invoke<unknown>('lsp_apply_source_action', {
        serverId,
        uri: request.uri,
        startLine: request.startLine,
        startCharacter: request.startCharacter,
        endLine: request.endLine,
        endCharacter: request.endCharacter,
        kindPrefixes: [...request.kindPrefixes],
        titles: [...request.titles],
        diagnostics: [...(request.diagnostics ?? [])],
      });
      const action = asRecord(asRecord(result)?.action);
      if (!action) return null;
      return {
        title: asText(action.title),
        kind: asText(action.kind),
        edit: action.edit ?? null,
      };
    } catch {
      return null;
    }
  }

  /**
   * Project-scoped `workspace/symbol` for one language server.
   *
   * Always resolves: a server that does not implement it answers empty, which is
   * indistinguishable from "no matches" — so the caller counts non-responders
   * rather than expecting an error.
   */
  async workspaceSymbols(ext: string, query: string): Promise<WorkspaceSymbol[]> {
    const trimmed = query.trim();
    if (!trimmed || !this.serverIds.has(ext)) return [];
    const raw = await this.sendSafeRequest<SymbolInformation[]>(ext, 'workspace/symbol', { query: trimmed });
    if (!Array.isArray(raw)) return [];
    const out: WorkspaceSymbol[] = [];
    for (const item of raw) {
      const record = asRecord(item);
      if (!record) continue;
      // `SymbolInformation` nests the position under `location`; a server that
      // answers `WorkspaceSymbol` puts it under `selectionRange`.
      const location = asRecord(record.location);
      const uri = asText(location?.uri) || asText(record.uri);
      const name = asText(record.name);
      if (!uri || !name) continue;
      const start =
        asRecord(asRecord(location?.range)?.start) ?? asRecord(asRecord(record.selectionRange)?.start);
      out.push({
        name,
        container: asText(record.containerName) || asText(record.container),
        uri,
        line: asNumber(start?.line) ?? 0,
        character: asNumber(start?.character) ?? 0,
      });
    }
    return out;
  }

  async getCompletionsTyped(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<CompletionItem[]> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return [];
    try {
      return await invoke<CompletionItem[]>('lsp_completion', { serverId, uri, line, character: column });
    } catch {
      return [];
    }
  }

  async getSignatureHelpTyped(
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<SignatureHelp | null> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return null;
    try {
      return await invoke<SignatureHelp>('lsp_signature_help', { serverId, uri, line, character: column });
    } catch {
      return null;
    }
  }

  async formatDocument(ext: string, uri: string, options?: FormattingOptions): Promise<LspTextEdit[]> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return [];
    try {
      return await invoke<LspTextEdit[]>('lsp_format', { serverId, uri, options: options ?? null });
    } catch {
      return [];
    }
  }

  /** `textDocument/rangeFormatting` — used by Format Selection. */
  async formatRange(
    ext: string,
    uri: string,
    range: LspRange,
    options?: FormattingOptions,
  ): Promise<LspTextEdit[]> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return [];
    try {
      return await invoke<LspTextEdit[]>('lsp_format_range', {
        serverId,
        uri,
        range,
        options: options ?? null,
      });
    } catch {
      return [];
    }
  }

  async rename(
    ext: string,
    uri: string,
    line: number,
    column: number,
    newName: string,
  ): Promise<WorkspaceEdit | null> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return null;
    try {
      return await invoke<WorkspaceEdit>('lsp_rename', { serverId, uri, line, character: column, newName });
    } catch {
      return null;
    }
  }

  async getDocumentSymbolsTyped(ext: string, uri: string): Promise<DocumentSymbol[]> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return [];
    try {
      return await invoke<DocumentSymbol[]>('lsp_document_symbols', { serverId, uri });
    } catch {
      return [];
    }
  }

  // ── Semantic tokens ──

  /**
   * Whether this server *declared* semantic tokens.
   *
   * A synchronous read of what `startServer` already learned from the `lsp_list`
   * capability probe, because there is no dedicated command for it and asking
   * again per request would be a round trip per keystroke to learn nothing new.
   *
   * It is a declaration, not a verdict, and `getSemanticTokens` does not gate on
   * it: the request is what decides, once. A false here means "the server's
   * `initialize` reply had no `semanticTokensProvider`", which most often means
   * the probe ran before the handshake was readable rather than that the feature
   * is absent.
   */
  supportsSemanticTokens(ext: string): boolean {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return false;
    if (this.semanticUnsupported.has(serverId)) return false;
    return this.semanticSupport.get(serverId) === true;
  }

  /**
   * Full-document tokens, or `null` for a server that cannot answer.
   *
   * The payload is returned raw — decoding is the editor's job, because monaco
   * wants the delta encoding itself and a decoded form would have to be
   * re-encoded for every token it hands back.
   *
   * `null` covers three different situations that all mean the same thing to a
   * caller: there is no server, the server has no semantic tokens, or the
   * request failed. Only the second is remembered (in `semanticUnsupported`),
   * because only the second will not change on the next keystroke — a 30 s
   * timeout while gopls is still indexing is not a missing feature, and giving
   * up on the server over it is how semantic highlighting ends up permanently
   * off in a big Go repository. So the first request is always spent even on a
   * server the probe said no to: the declaration is a hint, and this is the
   * authority.
   */
  async getSemanticTokens(
    ext: string,
    uri: string,
    version: string,
  ): Promise<SemanticTokensResult | null> {
    const serverId = this.serverIds.get(ext);
    if (!serverId) return null;
    if (this.semanticUnsupported.has(serverId)) return null;
    try {
      const raw = asRecord(
        await this.sendRequest(ext, 'textDocument/semanticTokens/full', {
          textDocument: { uri },
        }),
      );
      const data = raw?.data;
      if (!Array.isArray(data)) {
        // A reply that is not a token array is a server that cannot answer, and
        // colouring it would be inventing token types out of whatever it sent.
        this.semanticUnsupported.add(serverId);
        this.semanticSupport.set(serverId, false);
        return null;
      }
      const numbers: number[] = [];
      for (const value of data) {
        if (typeof value === 'number' && Number.isFinite(value)) numbers.push(value);
      }
      this.semanticSupport.set(serverId, true);
      // The model version stands in when the server sends no id: monaco compares
      // it against what it was last given, and a stable string is enough to
      // make that comparison mean "the same answer".
      const resultId = asText(raw?.resultId) || version;
      return { data: Uint32Array.from(numbers), resultId };
    } catch (e) {
      if (isMissingFeature(errorText(e))) {
        this.semanticUnsupported.add(serverId);
        this.semanticSupport.set(serverId, false);
      }
      return null;
    }
  }

  // ── Auto-restart state machine ──

  /**
   * A server process is gone.
   *
   * Three things happen, in this order, and the order is the contract:
   * the ids are dropped (so nothing addresses a corpse), the store is told the
   * server stopped, and only then is a restart scheduled. `onExit` first means
   * the phases the machine emits overwrite the transient "stopped" it leaves
   * behind, instead of racing it.
   */
  private handleExit(serverId: string): void {
    const exts = this.extsForServerId(serverId);
    for (const ext of exts) this.serverIds.delete(ext);
    this.semanticSupport.delete(serverId);
    this.semanticUnsupported.delete(serverId);
    this.callHierarchyDeclared.delete(serverId);
    this.typeHierarchyDeclared.delete(serverId);
    this.completionResolveDeclared.delete(serverId);
    this.hierarchyUnsupported.delete(serverId);
    this.announcedToServer.delete(serverId);
    this.onExit?.(serverId);
    if (this.destroyed) return;
    const byLanguage = new Map<string, string[]>();
    for (const ext of exts) {
      const languageId = this.getLanguageId(ext);
      byLanguage.set(languageId, [...(byLanguage.get(languageId) ?? []), ext]);
    }
    for (const [languageId, languageExts] of byLanguage) this.scheduleRestart(languageId, languageExts);
  }

  /**
   * One restart decision, and the only place that decision is made.
   *
   * The budget comes from `restartPolicy`, so the backoff table is unit-tested
   * without Tauri. When it is spent, the phase is `failed` and the notification
   * latch decides whether the user hears about it — a server that crashes ten
   * times in a row is one problem, not ten toasts.
   */
  private scheduleRestart(languageId: string, exts: string[]): void {
    if (this.destroyed) return;
    const state = this.stateFor(languageId);
    if (state.stableTimer) {
      clearTimeout(state.stableTimer);
      state.stableTimer = null;
    }
    if (state.timer) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    const delay = nextRestartDelayMs(state.attempts);
    if (delay === null) {
      this.onRestartPhase?.(exts, 'failed', undefined);
      if (!state.fatalNotified) {
        state.fatalNotified = true;
        this.onFatalFailure?.(exts, languageId);
      }
      return;
    }
    state.attempts += 1;
    this.onRestartPhase?.(exts, 'restarting', undefined);
    state.timer = setTimeout(() => {
      state.timer = null;
      void this.attemptRestart(languageId, exts, state);
    }, delay);
    unrefTimer(state.timer);
  }

  private async attemptRestart(
    languageId: string,
    exts: string[],
    state: RestartState,
  ): Promise<void> {
    const root = this.workspaceRoot;
    try {
      for (const ext of exts) {
        if (this.destroyed || root !== this.workspaceRoot || this.restartStates.get(languageId) !== state) return;
        await this.startServer(ext, root);
      }
      if (root === this.workspaceRoot && this.restartStates.get(languageId) === state) {
        this.onRestartPhase?.(exts, 'running', this.serverIds.get(exts[0]));
      }
    } catch (e) {
      if (root !== this.workspaceRoot || this.restartStates.get(languageId) !== state) return;
      this.onError?.(`[${languageId}] restart failed: ${errorText(e)}`);
      this.scheduleRestart(languageId, exts);
    }
  }

  /**
   * The process is up, so it is no longer part of whatever crash it followed.
   *
   * A pending restart is cancelled, and after `LSP_RESTART_STABLE_RESET_MS` of
   * uptime the attempt counter and the notification latch are rearmed — without
   * that, a server that crashed twice an hour apart, healthy in between, would
   * exhaust a two-attempt budget on its second crash of the day.
   */
  private noteStable(languageId: string): void {
    const state = this.stateFor(languageId);
    if (state.timer) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    if (state.stableTimer) clearTimeout(state.stableTimer);
    state.stableTimer = setTimeout(() => {
      state.stableTimer = null;
      state.attempts = 0;
      state.fatalNotified = false;
    }, LSP_RESTART_STABLE_RESET_MS);
    unrefTimer(state.stableTimer);
  }

  private stateFor(languageId: string): RestartState {
    let state = this.restartStates.get(languageId);
    if (!state) {
      state = { attempts: 0, timer: null, stableTimer: null, fatalNotified: false };
      this.restartStates.set(languageId, state);
    }
    return state;
  }

  /**
   * Learn what one server can do.
   *
   * `lsp_list` is the capability probe: it is the only place a server's
   * `initialize` reply is visible, and `semanticTokensProvider`,
   * `callHierarchyProvider` and `typeHierarchyProvider` are the fields that say
   * whether asking is worth a round trip. Read once per process — a restart
   * produces a new id and is probed again.
   *
   * A "no" here is recorded but deliberately does *not* poison the request: the
   * probe reads whatever the handshake has published by the time it runs, and a
   * server whose reply was not readable yet would then never be asked at all.
   */
  private async probeCapabilities(serverId: string): Promise<void> {
    try {
      const rows = await invoke<unknown>('lsp_list');
      const row = Array.isArray(rows)
        ? asRecord(rows.find((entry) => asText(asRecord(entry)?.server_id) === serverId))
        : undefined;
      const caps = asRecord(asRecord(row)?.capabilities);
      this.semanticSupport.set(serverId, !!asRecord(caps?.semanticTokensProvider));
      this.callHierarchyDeclared.set(serverId, hasCapability(caps, 'callHierarchyProvider'));
      this.typeHierarchyDeclared.set(serverId, hasCapability(caps, 'typeHierarchyProvider'));
      this.completionResolveDeclared.set(
        serverId,
        asRecord(caps?.completionProvider)?.resolveProvider === true,
      );
    } catch {
      // "Could not ask" is not "no": the first request decides.
      this.semanticSupport.set(serverId, false);
      this.callHierarchyDeclared.set(serverId, false);
      this.typeHierarchyDeclared.set(serverId, false);
      // completionResolveDeclared stays unknown on purpose: a failed probe must
      // not suppress resolve when the item itself carries `data`.
    }
  }

  /** Every extension currently pointed at this server id. */
  private extsForServerId(serverId: string): string[] {
    return [...this.serverIds.entries()]
      .filter(([, id]) => id === serverId)
      .map(([ext]) => ext);
  }

  /** `position`-shaped request helper, the shape most navigation methods share. */
  private atPosition(
    method: string,
    ext: string,
    uri: string,
    line: number,
    column: number,
  ): Promise<unknown> {
    return this.sendSafeRequest(ext, method, {
      textDocument: { uri },
      position: { line, character: column },
    });
  }

  // ── Helpers ──

  getServerId(ext: string): string | undefined {
    return this.serverIds.get(ext);
  }

  isRunning(ext: string): boolean {
    return this.serverIds.has(ext);
  }

  private getLanguageId(ext: string): string {
    const cfg = getLanguageRegistry().getConfigForExtension(ext);
    return cfg?.language_id ?? ext;
  }
}

// ── Semantic tokens: the legend, the palette, and the delta decoder ──
//
// The single biggest reason the editor read as monochrome is that nothing ever
// asked a server what an identifier *is*. Monarch knows a token's shape —
// keyword, string, comment — and six `--syntax-*` hues have to cover all of
// that. A server knows whether an identifier is a call, a receiver, a
// parameter, a struct field or a type, and those five must not be the same
// colour. The legend below is the wire contract (its index *is* the value the
// server sends), the palette is what each of those roles resolves to, and the
// decoder turns the relative payload back into absolute spans.

/**
 * LSP 3.17 `SemanticTokenTypes`, in spec order.
 *
 * The index of a type in this list is the wire value the server sends, so it
 * must never be reordered: `backend/src/lsp/mod.rs` declares exactly this
 * legend in the `initialize` payload, and a server encodes against whichever
 * list it was given. Changing one entry here without changing that one shifts
 * every type after it by one — which reads as "comments are coloured like
 * keywords" rather than as a wire bug.
 */
export const LSP_SEMANTIC_TOKEN_TYPES = [
  'namespace',
  'type',
  'class',
  'enum',
  'interface',
  'struct',
  'typeParameter',
  'parameter',
  'variable',
  'property',
  'enumMember',
  'event',
  'function',
  'method',
  'macro',
  'modifier',
  'comment',
  'string',
  'keyword',
  'number',
  'regexp',
  'operator',
  'decorator',
] as const;

export type LspSemanticTokenType = (typeof LSP_SEMANTIC_TOKEN_TYPES)[number];

/**
 * LSP 3.17 `SemanticTokenModifiers`, in spec order.
 *
 * A bitmask over this list, so the order is the wire contract rather than a
 * presentation choice: `1 << 4` is `deprecated` and `1 << 5` is `abstract`.
 */
export const LSP_SEMANTIC_TOKEN_MODIFIERS = [
  'declaration',
  'definition',
  'readonly',
  'static',
  'deprecated',
  'abstract',
  'async',
  'modification',
  'documentation',
  'defaultLibrary',
] as const;

export type LspSemanticTokenModifier = (typeof LSP_SEMANTIC_TOKEN_MODIFIERS)[number];

/**
 * What monaco needs: the legend it is handed back on every request. A copy, not
 * the tuples themselves — monaco holds it, and a legend that can be mutated
 * through the object it was given is a legend that can be corrupted.
 */
export const SEMANTIC_TOKEN_LEGEND = {
  tokenTypes: [...LSP_SEMANTIC_TOKEN_TYPES],
  tokenModifiers: [...LSP_SEMANTIC_TOKEN_MODIFIERS],
};

/**
 * Which theme tokens each role resolves to, first hit wins.
 *
 * Every type gets an entry, and a type with none is not "plain text" by
 * accident: monaco reports NO_STYLING for it and the token renders as flat body
 * text, which is the one outcome the whole feature exists to avoid.
 *
 * The `--sem-*` slots are declared once in `styles/tokens.css` and derived from
 * each theme's own hues, so one definition covers all sixteen. They lead the
 * list for every role a server can tell apart, because pointing a role at the
 * same `--syntax-*` token its regex rule already uses renders the server's
 * answer invisible — the "everything is the same colour" symptom, and the reason
 * `method` and `function` are separate slots rather than one shared hue. The
 * genuinely syntactic roles (string, number, comment, keyword, regexp) lead with
 * their `--syntax-*` token instead: whichever system classified them, a keyword
 * *is* the keyword colour.
 */
export const SEMANTIC_TOKEN_THEME_VARS: Record<LspSemanticTokenType, string[]> = {
  namespace: ['--sem-namespace', '--syntax-type', '--accent-2', '--text-muted'],
  type: ['--sem-type', '--syntax-type', '--accent-2'],
  class: ['--sem-type', '--sem-type', '--syntax-type', '--accent-2'],
  enum: ['--sem-type', '--sem-type', '--syntax-type', '--accent-2'],
  interface: ['--sem-type', '--sem-type', '--syntax-type', '--accent-2'],
  struct: ['--sem-type', '--sem-type', '--syntax-type', '--accent-2'],
  typeParameter: ['--sem-type', '--sem-parameter', '--syntax-type', '--accent-2'],
  parameter: ['--sem-parameter', '--text-main', '--info'],
  variable: ['--sem-variable', '--text-main', '--text-muted'],
  property: ['--sem-property', '--text-main', '--success'],
  enumMember: ['--sem-constant', '--warning', '--sem-type'],
  event: ['--sem-property', '--sem-namespace', '--info'],
  function: ['--sem-function', '--syntax-function', '--info'],
  method: ['--sem-method', '--sem-function', '--syntax-function', '--info'],
  macro: ['--sem-macro', '--accent', '--warning'],
  modifier: ['--sem-modifier', '--text-dim', '--text-muted'],
  comment: ['--syntax-comment', '--text-dim', '--text-muted'],
  string: ['--syntax-string', '--success', '--text-main'],
  keyword: ['--syntax-keyword', '--accent', '--info'],
  number: ['--syntax-number', '--warning', '--text-main'],
  regexp: ['--syntax-string', '--success', '--text-main'],
  operator: ['--sem-operator', '--text-muted', '--text-main'],
  decorator: ['--sem-decorator', '--accent', '--warning'],
};

/**
 * Saturation floor per role, or `undefined` for a role that keeps the theme's
 * tone as it is.
 *
 * A variable, a parameter and a plain field are read as body text; pushing
 * their colour past what the theme chose is what makes a theme look broken on a
 * file that happens to be mostly locals. A named role — a call, a receiver, a
 * type, an enum member — is the opposite: it is the one thing on the line the
 * reader is looking for, so it is pushed *up* until it clears the editor
 * background on every theme.
 *
 * An unknown type returns `undefined` rather than a default, so a typo cannot
 * silently recolour everything.
 */
const SEMANTIC_TOKEN_SATURATION: Record<string, number> = {
  namespace: 0.62,
  type: 0.68,
  class: 0.68,
  enum: 0.72,
  interface: 0.68,
  struct: 0.68,
  typeParameter: 0.7,
  parameter: 0.6,
  enumMember: 0.78,
  event: 0.66,
  function: 0.74,
  method: 0.74,
  macro: 0.72,
  modifier: 0.5,
  decorator: 0.76,
  operator: 0.5,
  keyword: 0.78,
  string: 0.82,
  number: 0.85,
  comment: 0.5,
};

/** How hard to push a role's colour, or `undefined` to leave it alone. */
export function semanticTokenSaturate(type: string): number | undefined {
  return SEMANTIC_TOKEN_SATURATION[type];
}

/**
 * The type an unresolvable index decodes to.
 *
 * A server that answers with an index this legend does not have is a server
 * whose legend we did not declare, and dropping the token would leave a hole in
 * the line. `variable` is the honest reading of an identifier nobody classified
 * further — and it has a theme token, so the span still resolves to something.
 */
const FALLBACK_TOKEN_TYPE: LspSemanticTokenType = 'variable';

/**
 * Decode the relative `textDocument/semanticTokens/full` payload into absolute
 * spans with legend names resolved.
 *
 * The encoding is five integers per token — `deltaLine`, `deltaStart`,
 * `length`, `tokenType`, `tokenModifiers` — and the two position fields are
 * relative in different ways, which is the whole difficulty: the *first* token
 * of a line is absolute in its character offset, and every token after it is
 * measured from the previous token, whichever line that token was on.
 *
 * Total by construction. A truncated group of five is not a token, an index
 * outside the legend falls back rather than producing a span that resolves to
 * nothing, and a zero-length token — which paints nothing and is what several
 * servers emit for a token they later retract — is dropped rather than
 * rendered as a caret-width smudge.
 */
export function decodeSemanticTokens(data: readonly number[] | Uint32Array): SemanticTokenSpan[] {
  const types = LSP_SEMANTIC_TOKEN_TYPES as readonly string[];
  const names = LSP_SEMANTIC_TOKEN_MODIFIERS as readonly string[];
  const spans: SemanticTokenSpan[] = [];
  let line = 0;
  let startChar = 0;
  for (let i = 0; i + 4 < data.length; i += 5) {
    const deltaLine = data[i];
    const deltaStart = data[i + 1];
    const length = data[i + 2];
    const modifierBits = data[i + 4];
    line += deltaLine;
    startChar = deltaLine === 0 ? startChar + deltaStart : deltaStart;
    if (!(length > 0)) continue;
    const modifiers: string[] = [];
    for (let bit = 0; bit < names.length; bit++) {
      if ((modifierBits & (1 << bit)) !== 0) modifiers.push(names[bit]);
    }
    spans.push({
      line,
      startChar,
      length,
      tokenType: (types[data[i + 3]] ?? FALLBACK_TOKEN_TYPE) as LspSemanticTokenType,
      modifiers,
    });
  }
  return spans;
}

/** A restart timer must never be the reason a process stays alive. */
function unrefTimer(timer: ReturnType<typeof setTimeout>): void {
  (timer as unknown as { unref?: () => void }).unref?.();
}

/** `file://` URI for a directory, matching the proxy's own encoding. */
function folderUri(dir: string): string {
  const normalized = dir.replace(/\\/g, '/');
  return normalized.startsWith('/') ? `file://${normalized}` : `file:///${normalized}`;
}

/** The folder's own name, which is what a workspace-folder entry is labelled with. */
function folderName(dir: string): string {
  const parts = dir.replace(/\\/g, '/').replace(/\/+$/, '').split('/');
  return parts[parts.length - 1] || 'workspace';
}

/** Case- and whitespace-insensitive action title, for the re-fetch match. */
function normalizeTitle(title: string): string {
  return title.trim().toLowerCase();
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : undefined;
}

function asText(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function asNumber(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

/**
 * Whether a server's `initialize` reply carries a capability, in either of the
 * two spellings the spec allows: `true` and an options object both mean yes,
 * `false` and absent both mean no.
 */
function hasCapability(caps: Record<string, unknown> | undefined, field: string): boolean {
  const value = caps?.[field];
  return value === true || asRecord(value) !== undefined;
}

/** A range-shaped list, with a malformed entry dropped rather than trusted. */
function asRangeList(value: unknown): LspRange[] {
  if (!Array.isArray(value)) return [];
  const out: LspRange[] = [];
  for (const entry of value) {
    const record = asRecord(entry);
    const start = asRecord(record?.start);
    const end = asRecord(record?.end);
    const line = asNumber(start?.line);
    const character = asNumber(start?.character);
    if (line === undefined || character === undefined) continue;
    out.push({
      start: { line, character },
      end: {
        line: asNumber(end?.line) ?? line,
        character: asNumber(end?.character) ?? character,
      },
    });
  }
  return out;
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * Whether a failed request means "this server does not implement that", as
 * opposed to "it did not answer in time".
 *
 * The distinction is the whole reason a transient failure is retried: JSON-RPC
 * reports an unknown method as error code -32601, which every proxy serialises
 * into a message containing "method not found". A timeout has to fall through
 * to the next attempt.
 */
function isMissingFeature(message: string): boolean {
  return /method not found|not supported|unsupported|unhandled method|-32601/i.test(message);
}

let _client: LspClient | null = null;

export function getLspClient(): LspClient {
  if (!_client) {
    _client = new LspClient();
  }
  return _client;
}

export function setLspClient(client: LspClient): void {
  _client = client;
}