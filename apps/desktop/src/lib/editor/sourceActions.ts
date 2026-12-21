// Whole-file and refactor source actions, resolved from what the language server
// actually offers.
//
// Two mechanisms, chosen per action rather than uniformly:
//
//   organize imports  The servers already expose it as
//                     `source.organizeImports`, and the client advertises
//                     `codeActionKind.valueSet: ["quickfix","refactor","source"]`
//                     (backend/src/lsp/mod.rs:216) so they are told we want it.
//                     It therefore needs no new wire path: `lsp_code_actions` +
//                     `lsp_apply_code_action` do the whole job, and monaco's own
//                     `editor.action.organizeImports` (`Shift+Alt+O`) already
//                     drove them before this file existed. `runCursorSourceAction`
//                     is the same path made explicit and accountable.
//
//   extract / inline  Range-shaped, and the existing `lsp_code_actions` sends a
//                     zero-width range, which is exactly what rust-analyzer
//                     needs to refuse an extract. Those go through
//                     `lsp_apply_source_action` (backend/src/code_actions.rs),
//                     which sends the real selection and applies the match in the
//                     same call.
//
// What is NOT here: a local implementation of either refactoring. A hand-rolled
// extract that gets the capture list or the return path wrong does not fail, it
// silently produces a program that compiles and behaves differently - which is
// worse than not offering the button. Every action below either comes from the
// server or reports that the server did not offer it.
import type { LspClient } from '../lsp/lspClient';
import { applyWorkspaceEdit, normalizeWorkspaceEdit } from '../lsp/workspaceEdit';

/** The only thing this module needs of the client; a stub satisfies it in tests. */
export type SourceActionClient = Pick<
  LspClient,
  'isRunning' | 'getCodeActions' | 'applyCodeActionByTitle' | 'applySourceAction'
>;

export interface SourceActionRequest {
  /** Extension the document's language server is keyed on (`ts`, `rs`, …). */
  ext: string;
  /** `file://` URI, the same encoding the document was announced with. */
  uri: string;
  /** 0-based, LSP. */
  startLine: number;
  startCharacter: number;
  endLine: number;
  endCharacter: number;
  /** Markers at the position, for the servers that gate quickfixes on them. */
  diagnostics?: unknown[];
  /** Human name of the language, for the "not offered" message. */
  serverLabel?: string;
}

export type SourceActionStatus =
  /** The server offered it and its edits are now in the model (undoable). */
  | 'applied'
  /** No server process for this language. */
  | 'no-server'
  /** The command needs a selection and there is none. */
  | 'no-selection'
  /** The server has no such action at this position. Not a failure. */
  | 'not-offered'
  /** Offered, but it produced no WorkspaceEdit (a command-only action). */
  | 'no-edit'
  /** The request or the apply failed. */
  | 'failed';

export interface SourceActionOutcome {
  status: SourceActionStatus;
  /** The action's own title, when one was matched - never a title we invented. */
  title?: string;
  /** Which language server answered, for the "not offered" message. */
  server?: string;
  /** Files the edit could not be written. */
  failedFiles?: string[];
  error?: string;
}

/** The only kind every server agrees on for organizing imports. */
export const ORGANIZE_IMPORTS_KIND = 'source.organizeImports';

/**
 * Refactor kinds are exact on purpose.
 *
 * `refactor.extract` as a prefix would also match `refactor.extract.block` and
 * `refactor.extract.statement`, so asking for "Extract Function" could run a
 * block extraction that moves a different number of lines. The command then
 * reports that the server did not offer *this* refactoring, which is a far
 * smaller failure than a surprise edit.
 */
export const EXTRACT_FUNCTION_KIND = 'refactor.extract.function';
export const INLINE_FUNCTION_KINDS = ['refactor.inline.function', 'refactor.inline.method'] as const;

/**
 * Titles are the fallback for servers that answer with a bare `Command` (no
 * `kind` at all, which the spec allows). Only exact phrases are listed.
 *
 * Deliberately NOT matched: "reorder imports" (rust-analyzer's
 * `rust::reorderImports`, a sort) and "sort imports". Running a different
 * refactor than the one that was asked for, under the same name, is the same
 * class of bug as a hand-rolled extract.
 */
export const ORGANIZE_IMPORT_TITLES = ['organize imports'] as const;
export const EXTRACT_FUNCTION_TITLES = ['extract function'] as const;
export const INLINE_FUNCTION_TITLES = ['inline function', 'inline method'] as const;

function actionTitle(action: unknown): string {
  if (typeof action !== 'object' || action === null) return '';
  const title = (action as Record<string, unknown>).title;
  return typeof title === 'string' ? title.trim().toLowerCase() : '';
}

function actionKind(action: unknown): string {
  if (typeof action !== 'object' || action === null) return '';
  const kind = (action as Record<string, unknown>).kind;
  return typeof kind === 'string' ? kind.trim() : '';
}

/** Kind match: exact, or a dotted child (`source` matches `source.organizeImports`). */
export function kindMatches(kind: string, wanted: string): boolean {
  if (!kind || !wanted) return false;
  return kind === wanted || kind.startsWith(`${wanted}.`);
}

export interface ActionMatcher {
  /**
   * Kinds that all express the same user intent. More than one is fine (inline
   * function and inline method), as long as each would be a correct thing to
   * run - a matcher whose entries disagree (`refactor.extract` +
   * `refactor.extract.function`) would let the server's order choose which
   * refactoring actually happens.
   */
  kinds: readonly string[];
  titles: readonly string[];
}

export function matchesAction(action: unknown, { kinds, titles }: ActionMatcher): boolean {
  const kind = actionKind(action);
  if (kinds.some((wanted) => kindMatches(kind, wanted))) return true;
  const title = actionTitle(action);
  return title.length > 0 && titles.includes(title);
}

export const ORGANIZE_IMPORTS_MATCHER: ActionMatcher = {
  kinds: [ORGANIZE_IMPORTS_KIND],
  titles: ORGANIZE_IMPORT_TITLES,
};
export const EXTRACT_FUNCTION_MATCHER: ActionMatcher = {
  kinds: [EXTRACT_FUNCTION_KIND],
  titles: EXTRACT_FUNCTION_TITLES,
};
export const INLINE_FUNCTION_MATCHER: ActionMatcher = {
  kinds: INLINE_FUNCTION_KINDS,
  titles: INLINE_FUNCTION_TITLES,
};

function firstMatch(actions: readonly unknown[], matcher: ActionMatcher): number {
  return actions.findIndex((action) => matchesAction(action, matcher));
}

function titleOf(action: unknown): string {
  const title = (action as { title?: unknown } | null)?.title;
  return typeof title === 'string' ? title : '';
}

async function finish(outcome: SourceActionOutcome, applied: unknown): Promise<SourceActionOutcome> {
  if (outcome.status !== 'applied') return outcome;
  if (applied === null || applied === undefined) return { ...outcome, status: 'no-edit' };
  const summary = await applyWorkspaceEdit(normalizeWorkspaceEdit(applied));
  if (summary.failed.length > 0) {
    return {
      ...outcome,
      status: 'failed',
      failedFiles: summary.failed.map((f) => f.path),
      error: summary.failed[0]?.error,
    };
  }
  return outcome;
}

/**
 * Run a whole-file `source.*` action at the cursor, through the shared
 * `lsp_code_actions` / `lsp_apply_code_action` pair - the identical path the
 * lightbulb takes, so the two can never disagree about what the server offers.
 *
 * The apply is `applyWorkspaceEdit`, i.e. one composite `pushEditOperations` per
 * model: a single undo step, and open models only (a target with no live model
 * goes through the backend writer).
 */
export async function runCursorSourceAction(
  client: SourceActionClient,
  request: SourceActionRequest,
  matcher: ActionMatcher,
): Promise<SourceActionOutcome> {
  const server = request.serverLabel ?? 'the language server';
  if (!request.uri || !client.isRunning(request.ext)) return { status: 'no-server', server };
  const diagnostics = request.diagnostics ?? [];
  const actions = await client.getCodeActions(
    request.ext,
    request.uri,
    request.startLine,
    request.startCharacter,
    diagnostics,
  );
  const index = firstMatch(actions, matcher);
  if (index < 0) return { status: 'not-offered', server };
  const title = titleOf(actions[index]);
  const applied = await client.applyCodeActionByTitle(request.ext, index, title, {
    uri: request.uri,
    line: request.startLine,
    column: request.startCharacter,
    diagnostics,
  });
  return finish({ status: 'applied', title, server }, applied);
}

/**
 * Run a range-shaped `refactor.*` action. The server picks the action; this
 * never rewrites code itself.
 */
export async function runRangeSourceAction(
  client: SourceActionClient,
  request: SourceActionRequest,
  matcher: ActionMatcher,
): Promise<SourceActionOutcome> {
  const server = request.serverLabel ?? 'the language server';
  if (!request.uri || !client.isRunning(request.ext)) return { status: 'no-server', server };
  const hit = await client.applySourceAction(request.ext, {
    uri: request.uri,
    startLine: request.startLine,
    startCharacter: request.startCharacter,
    endLine: request.endLine,
    endCharacter: request.endCharacter,
    kindPrefixes: [...matcher.kinds],
    titles: [...matcher.titles],
    diagnostics: request.diagnostics ?? [],
  });
  if (!hit) return { status: 'not-offered', server };
  return finish({ status: 'applied', title: hit.title || undefined, server }, hit.edit);
}

/** One sentence for a notification; the only place an outcome becomes prose. */
export function describeSourceAction(
  outcome: SourceActionOutcome,
  label: string,
): { message: string; level: 'info' | 'error' | 'success' } {
  switch (outcome.status) {
    case 'applied':
      return { message: `${label} — ${outcome.title ?? 'applied'}.`, level: 'success' };
    case 'no-server':
      return { message: `${label} needs a running language server for this file.`, level: 'error' };
    case 'no-selection':
      return { message: `${label} needs a selection first.`, level: 'error' };
    case 'not-offered':
      return {
        message: `${outcome.server ?? 'The language server'} did not offer "${label}" here.`,
        level: 'info',
      };
    case 'no-edit':
      return { message: `${label} returned no edits to apply.`, level: 'error' };
    case 'failed':
      return {
        message: `${label} failed${outcome.error ? `: ${outcome.error}` : '.'}`,
        level: 'error',
      };
  }
}
