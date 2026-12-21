import { invoke } from '../transport';
import {
  readPersistedLspSettings,
  resolveLspAutoInstall,
} from '../lsp/autoInstallPolicy';

/**
 * Read-only LSP actions for the agent window's file viewer.
 *
 * This is a thin wrapper over `agent_lsp_view`, which resolves through the same
 * process-wide language-server manager as the editor and the agent's `lsp_*`
 * tools. It is not a second LSP client: `sandboxRoot` is the thread's checkout
 * (the project root for a normal run, the isolated worktree otherwise), and the
 * backend refuses any path outside it. The agent window must not instantiate
 * `LspClient` just to populate the viewer — that would give the same checkout a
 * second frontend state machine, not a second server.
 *
 * Call sites: the ADE file panel (diagnostics/symbols for the open file;
 * definition/references/hover once a cursor position exists).
 */
export type AgentLspOp =
  | 'diagnostics'
  | 'definition'
  | 'references'
  | 'hover'
  | 'symbols';

/** A 1-based path position, as the backend normalises every answer. */
export interface AgentLspLocation {
  path: string;
  line: number;
  character: number;
}

export interface AgentLspSymbol {
  name: string;
  /** LSP `SymbolKind`, a number; the surface maps it to a label. */
  kind: number;
  detail: string;
  line: number;
  character: number;
  children?: AgentLspSymbol[];
}

/** The severity vocabulary of `zed_diagnostics::types`. */
export type AgentLspSeverity = 'Error' | 'Warning' | 'Info' | 'Hint';

export interface AgentLspDiagnostic {
  file_path: string;
  line: number;
  character: number;
  end_line: number;
  end_character: number;
  severity: AgentLspSeverity;
  message: string;
  source: string;
  code: string | null;
}

/**
 * `confirmed` is the whole freshness contract: an empty unconfirmed result is
 * not a clean file. `state` names why (`starting or installing`, `running,
 * publish pending`, `confirmed`), which is the same wording `check_diagnostics`
 * gives the model.
 */
export interface AgentLspDiagnosticsResult {
  op: 'diagnostics';
  confirmed: boolean;
  state: string;
  version: number | null;
  summary: {
    error_count: number;
    warning_count: number;
    info_count: number;
    hint_count: number;
  };
  diagnostics: AgentLspDiagnostic[];
}

export interface AgentLspLocationsResult {
  op: 'definition' | 'references';
  locations: AgentLspLocation[];
}

export interface AgentLspHoverResult {
  op: 'hover';
  text: string;
}

export interface AgentLspSymbolsResult {
  op: 'symbols';
  symbols: AgentLspSymbol[];
}

export type AgentLspResult =
  | AgentLspDiagnosticsResult
  | AgentLspLocationsResult
  | AgentLspHoverResult
  | AgentLspSymbolsResult;

export interface AgentLspViewRequest {
  /** The thread checkout: project root, or its isolated worktree. */
  sandboxRoot: string;
  /**
   * The base project the checkout belongs to. A worktree path is not a project
   * key, so pass this when `sandboxRoot` is a worktree; the auto-install policy
   * is resolved from the project, not the worktree. Defaults to `sandboxRoot`.
   */
  projectPath?: string | null;
  /** Override the resolved automatic-install policy (tests / advanced callers). */
  allowInstall?: boolean;
  /** A path inside `sandboxRoot`, relative or absolute. */
  path: string;
  op: AgentLspOp;
  /** 1-based; required for definition/references/hover. */
  line?: number;
  /** 1-based; defaults to 1 when a position is required. */
  character?: number;
}

/**
 * Ask the backend for one read-only LSP answer. Never starts a second server:
 * an existing server for this checkout is reused, and a cold start is the same
 * one the agent's `check_diagnostics`/`lsp_*` tools perform.
 */
export async function agentLspView(
  request: AgentLspViewRequest,
): Promise<AgentLspResult> {
  // Resolve the policy for the project (not the worktree), so a viewer lookup
  // in an isolated checkout cannot auto-install on another project's setting.
  const allowInstall =
    request.allowInstall ??
    resolveLspAutoInstall(
      readPersistedLspSettings(),
      request.projectPath ?? request.sandboxRoot,
    );
  // `invoke` takes an index-signature object; the request interface is
  // intentionally closed so call sites cannot smuggle extra fields.
  const args: Record<string, unknown> = {
    sandboxRoot: request.sandboxRoot,
    path: request.path,
    op: request.op,
    line: request.line,
    character: request.character,
    allowInstall,
  };
  return invoke<AgentLspResult>('agent_lsp_view', args);
}
