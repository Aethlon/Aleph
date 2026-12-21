// LSP WorkspaceEdit plumbing.
//
// Normalizes both WorkspaceEdit shapes (`changes` map and `documentChanges`
// array) and applies them:
//  - files with a live monaco model are edited in-editor via a single
//    composite `pushEditOperations` call (keeps the undo stack intact),
//  - closed files go to the backend `apply_workspace_edit` command which
//    writes them on disk.
//
// LSP ranges and the backend DTO are 0-based UTF-16 offsets; monaco is
// 1-based (lineNumber/column), so conversion happens only at the monaco edge.
import { invoke } from '@tauri-apps/api/core';
import * as monaco from 'monaco-editor';
import { useStore } from '../../store';

export interface LspPosition {
  line: number;
  character: number;
}

export interface LspRange {
  start: LspPosition;
  end: LspPosition;
}

export interface LspTextEdit {
  range: LspRange;
  newText: string;
  /** present on AnnotatedTextEdit */
  annotationId?: string;
}

export interface NormalizedEditTarget {
  uri: string;
  edits: LspTextEdit[];
}

/** WorkspaceEdit reduced to per-uri text edit lists, order preserved. */
export type NormalizedWorkspaceEdit = NormalizedEditTarget[];

/** Backend contract for `apply_workspace_edit` (0-based UTF-16 offsets). */
export interface FileEditDto {
  path: string;
  line: number;
  character: number;
  endLine: number;
  endCharacter: number;
  newText: string;
}

export interface WsApplyReport {
  appliedFiles: string[];
  failed: { path: string; error: string }[];
}

export interface ApplySummary {
  openModels: number;
  filesWritten: string[];
  failed: { path: string; error: string }[];
}

// -- Pure converters ---------------------------------------------------------

/** file:// URI ? absolute filesystem path (forward slashes, like pathToUri input). */
export function uriToFsPath(uri: string): string {
  let s = uri.startsWith('file://') ? uri.slice('file://'.length) : uri;
  try {
    s = decodeURIComponent(s);
  } catch {
    /* keep raw */
  }
  // Windows drive URIs look like /C:/… → C:/…
  return s.replace(/^\/([A-Za-z]:)/, '$1');
}

/** LSP range + replacement ? backend FileEditDto. Both sides are 0-based UTF-16. */
export function lspRangeToDto(path: string, range: LspRange, newText: string): FileEditDto {
  return {
    path,
    line: range.start.line,
    character: range.start.character,
    endLine: range.end.line,
    endCharacter: range.end.character,
    newText,
  };
}

function isPosition(v: unknown): v is LspPosition {
  return (
    typeof v === 'object' &&
    v !== null &&
    typeof (v as LspPosition).line === 'number' &&
    typeof (v as LspPosition).character === 'number'
  );
}

function isTextEdit(e: unknown): e is LspTextEdit {
  if (typeof e !== 'object' || e === null) return false;
  const t = e as Partial<LspTextEdit>;
  if (typeof t.newText !== 'string') return false;
  if (
    typeof t.range !== 'object' ||
    t.range === null ||
    !isPosition(t.range.start) ||
    !isPosition(t.range.end)
  ) {
    return false;
  }
  return true;
}

/**
 * Accepts an LSP WorkspaceEdit in either shape:
 *  - `{ changes: { [uri]: TextEdit[] } }`
 *  - `{ documentChanges: [{ textDocument: { uri }, edits }] }` where edits may
 *    be plain TextEdits or AnnotatedTextEdits (annotationId preserved).
 * Resource operations (create/rename/delete) are skipped. Duplicate uris merge.
 */
export function normalizeWorkspaceEdit(raw: unknown): NormalizedWorkspaceEdit {
  const byUri = new Map<string, LspTextEdit[]>();
  const push = (uri: string, edit: unknown) => {
    if (!uri || !isTextEdit(edit)) return;
    const list = byUri.get(uri) ?? [];
    const annotated = edit as { annotationId?: unknown };
    const out: LspTextEdit =
      typeof annotated.annotationId === 'string'
        ? { range: edit.range, newText: edit.newText, annotationId: annotated.annotationId }
        : { range: edit.range, newText: edit.newText };
    list.push(out);
    byUri.set(uri, list);
  };

  if (typeof raw === 'object' && raw !== null) {
    const ws = raw as {
      changes?: Record<string, unknown[]>;
      documentChanges?: Array<{
        kind?: string;
        textDocument?: { uri?: unknown };
        edits?: unknown[];
      }>;
    };
    if (ws.changes && typeof ws.changes === 'object') {
      for (const [uri, edits] of Object.entries(ws.changes)) {
        if (!Array.isArray(edits)) continue;
        for (const e of edits) push(uri, e);
      }
    }
    if (Array.isArray(ws.documentChanges)) {
      for (const dc of ws.documentChanges) {
        if (!dc || typeof dc !== 'object') continue;
        // createFile / renameFile / deleteFile operations carry `kind` and no
        // inline text edits - unsupported here, skip silently.
        if (typeof dc.kind === 'string' && dc.kind !== 'annotate') continue;
        const uri = dc.textDocument?.uri;
        if (typeof uri !== 'string') continue;
        if (!Array.isArray(dc.edits)) continue;
        for (const e of dc.edits) push(uri, e);
      }
    }
  }

  return [...byUri.entries()].map(([uri, edits]) => ({ uri, edits }));
}

// -- Edit ordering / overlap helpers -----------------------------------------

function posCompare(a: LspPosition, b: LspPosition): number {
  return a.line - b.line || a.character - b.character;
}

/**
 * Sort descending by start position so applying edits back-to-front never
 * invalidates later ranges. Equal starts keep their original relative order
 * (insertion-stable).
 */
export function sortEditsDescending(edits: LspTextEdit[]): LspTextEdit[] {
  return [...edits].sort((a, b) => -posCompare(a.range.start, b.range.start));
}

/**
 * Client-side ambiguity guard: true when any two non-insertion ranges overlap.
 * Zero-length ranges (pure inserts) only count as overlapping when they fall
 * strictly inside another edit's span; multiple inserts at the same point are
 * fine.
 */
export function detectOverlappingEdits(edits: ReadonlyArray<{ range: LspRange }>): boolean {
  if (edits.length < 2) return false;
  const asc = [...edits].sort((a, b) => posCompare(a.range.start, b.range.start));
  for (let i = 1; i < asc.length; i++) {
    const prev = asc[i - 1]!;
    const cur = asc[i]!;
    if (posCompare(cur.range.start, prev.range.end) < 0 && posCompare(prev.range.start, cur.range.end) < 0) {
      return true;
    }
  }
  return false;
}

// -- Application -------------------------------------------------------------

function getModelForUri(uri: string): monaco.editor.ITextModel | null {
  try {
    return monaco.editor.getModel(monaco.Uri.parse(uri));
  } catch {
    return null;
  }
}

/**
 * Apply LSP TextEdits to a live monaco model as one composite operation
 * (single undo stop). Edits are sorted descending before pushing so earlier
 * application does not shift pending ranges. Returns true when anything was
 * applied.
 */
export function pushLspTextEditsToModel(
  model: monaco.editor.ITextModel,
  edits: readonly LspTextEdit[],
): boolean {
  const ops: monaco.editor.IIdentifiedSingleEditOperation[] = sortEditsDescending([...edits]).map(
    (e) => ({
      // LSP is 0-based ? monaco is 1-based (+1 both axes)
      range: {
        startLineNumber: Math.max(1, e.range.start.line + 1),
        startColumn: Math.max(1, e.range.start.character + 1),
        endLineNumber: Math.max(1, e.range.end.line + 1),
        endColumn: Math.max(1, e.range.end.character + 1),
      },
      text: e.newText,
      forceMoveMarkers: false,
    }),
  );
  if (ops.length === 0) return false;
  model.pushEditOperations([], ops, () => null);
  return true;
}

function markModelDirty(path: string): void {
  const store = useStore.getState();
  // Match an existing dirty entry regardless of separator style so saving via
  // MonacoEditor clears the same flag we set here.
  const norm = (p: string) => p.replace(/\\/g, '/').toLowerCase();
  const existing = store.dirtyFiles.find((p) => norm(p) === norm(path));
  store.setFileDirty(existing ?? path, true);
}

/**
 * Apply a normalized WorkspaceEdit. Open models get undoable in-editor edits;
 * every other target is batched into one `apply_workspace_edit` invoke.
 * Failures are surfaced through the global notification util.
 */
export async function applyWorkspaceEdit(wsEdit: NormalizedWorkspaceEdit | null | undefined): Promise<ApplySummary> {
  const summary: ApplySummary = { openModels: 0, filesWritten: [], failed: [] };
  const dtoByFile = new Map<string, FileEditDto[]>();

  for (const target of wsEdit ?? []) {
    if (!target?.uri || !Array.isArray(target.edits) || target.edits.length === 0) continue;

    const model = getModelForUri(target.uri);
    if (model && !model.isDisposed()) {
      if (pushLspTextEditsToModel(model, target.edits)) {
        summary.openModels += 1;
        markModelDirty(uriToFsPath(target.uri));
      }
      continue;
    }

    const path = uriToFsPath(target.uri);
    const list = dtoByFile.get(path) ?? [];
    for (const e of target.edits) list.push(lspRangeToDto(path, e.range, e.newText));
    dtoByFile.set(path, list);
  }

  const dtos: FileEditDto[] = [];
  for (const [path, list] of dtoByFile) {
    if (
      detectOverlappingEdits(
        list.map((d) => ({
          range: {
            start: { line: d.line, character: d.character },
            end: { line: d.endLine, character: d.endCharacter },
          },
        })),
      )
    ) {
      summary.failed.push({ path, error: 'overlapping edits - refusing ambiguous write' });
      continue;
    }
    dtos.push(...list);
  }

  if (dtos.length > 0) {
    try {
      const report = await invoke<WsApplyReport>('apply_workspace_edit', { edits: dtos });
      summary.filesWritten = Array.isArray(report?.appliedFiles) ? report.appliedFiles : [];
      if (Array.isArray(report?.failed)) summary.failed.push(...report.failed);
    } catch (e) {
      for (const p of dtoByFile.keys()) summary.failed.push({ path: p, error: String(e) });
    }
  }

  if (summary.failed.length > 0) {
    const first = summary.failed[0]!;
    useStore.getState().addNotification(
      summary.failed.length > 1
        ? `Workspace edit failed (${summary.failed.length} files), first: ${first.path} — ${first.error}`
        : `Workspace edit failed: ${first.path} — ${first.error}`,
      'error',
    );
  }

  return summary;
}
