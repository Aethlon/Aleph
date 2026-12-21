// Shared document-symbol fetching hook.
//
// Lifted out of MonacoEditor's breadcrumbs so multiple consumers (breadcrumb
// chain + OutlinePanel) share one module-level cache keyed by path. Fetches
// are debounced 250 ms, guarded by a content snapshot (unchanged documents
// never re-query the language server), and retried up to 2× at 800 ms when a
// server returns an empty list (servers often answer before indexing finishes
// — same behaviour the breadcrumbs had inlined).
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getLspClient } from '../lib/lsp/lspClient';
import { monaco, extForName, pathToUri } from '../lib/editor/monacoSetup';

export interface DocumentSymbolNode {
  name?: string;
  detail?: string;
  kind?: number;
  range?: { start: { line: number; character: number }; end?: { line: number; character: number } };
  selectionRange?: { start: { line: number; character: number }; end?: { line: number; character: number } };
  children?: DocumentSymbolNode[];
}

interface SymbolCacheEntry {
  /** model.getValue() snapshot taken at fetch time - null when unavailable */
  snapshot: string | null;
  symbols: DocumentSymbolNode[];
  /** true once the fetch produced results OR gave up retrying */
  settled: boolean;
}

const CACHE_MAX = 40;
const FETCH_DEBOUNCE_MS = 250;
const RETRY_DELAY_MS = 800;
const MAX_RETRIES = 2;

// Module-level so every hook consumer shares the same entries.
const symbolCache = new Map<string, SymbolCacheEntry>();

/** Drop cached symbols for one path, or everything when omitted. */
export function invalidateSymbols(path?: string): void {
  if (path === undefined) symbolCache.clear();
  else symbolCache.delete(path);
}

function sanitizeSymbols(raw: unknown): DocumentSymbolNode[] {
  if (!Array.isArray(raw)) return [];
  const out: DocumentSymbolNode[] = [];
  for (const s of raw as DocumentSymbolNode[]) {
    if (!s || typeof s.name !== 'string' || s.name.length === 0 || !s.range) continue;
    out.push(s);
  }
  return out;
}

function trimCache(): void {
  while (symbolCache.size > CACHE_MAX) {
    const oldest = symbolCache.keys().next().value as string | undefined;
    if (oldest === undefined) break;
    symbolCache.delete(oldest);
  }
}

/**
 * Cursor line (1-based, Monaco numbering) of the editor the user is typing in,
 * for `path`. Monaco publishes no global cursor event, so the owning editor is
 * resolved from getEditors() + hasTextFocus(). Returns null when that file has
 * no focused editor, which makes the consumer's highlight clear rather than
 * go stale - that is why this hook exists instead of a required prop.
 */
export function useMonacoCursorLine(path: string): number | null {
  const uri = useMemo(() => (path ? pathToUri(path) : ''), [path]);
  const [line, setLine] = useState<number | null>(null);

  useEffect(() => {
    if (!uri) {
      setLine(null);
      return;
    }
    const read = () => {
      const editor = monaco.editor
        .getEditors()
        .find((e) => e.hasTextFocus() && e.getModel()?.uri.toString() === uri);
      const next = editor?.getPosition()?.lineNumber ?? null;
      setLine((prev) => (prev === next ? prev : next));
    };
    read();
    const disposables: monaco.IDisposable[] = [];
    const attach = (ed: ReturnType<typeof monaco.editor.getEditors>[number]) => {
      disposables.push(
        ed.onDidChangeCursorPosition(read),
        ed.onDidFocusEditorText(read),
        ed.onDidBlurEditorText(read),
      );
    };
    monaco.editor.getEditors().forEach(attach);
    disposables.push(monaco.editor.onDidCreateEditor(attach));
    document.addEventListener('focusin', read);
    return () => {
      for (const d of disposables) d.dispose();
      document.removeEventListener('focusin', read);
    };
  }, [uri]);

  return line;
}

export interface UseDocumentSymbolsResult {
  symbols: DocumentSymbolNode[];
  loading: boolean;
  /** Set when the language server could not be reached at all; a server that
   *  simply has not finished indexing reports an empty list, not an error. */
  error: string | null;
}

/**
 * Debounced document symbols for `path`, shared through the module cache.
 * Refetches when the path changes or the underlying Monaco model content
 * changes; skips the LSP round-trip when the content snapshot is unchanged.
 */
export function useDocumentSymbols(path: string, enabled = true): UseDocumentSymbolsResult {
  const [symbols, setSymbols] = useState<DocumentSymbolNode[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const name = useMemo(() => path.split(/[/\\]/).pop() ?? path, [path]);
  const ext = useMemo(() => extForName(name), [name]);
  const uri = useMemo(() => pathToUri(path), [path]);

  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const retryRef = useRef(0);
  const disposedRef = useRef(false);
  const uriRef = useRef(uri);
  uriRef.current = uri;

  const doFetchRef = useRef<() => Promise<void>>(async () => {});

  /** Debounced fetch scheduling - stable identity, always runs latest fetcher. */
  const scheduleFetch = useCallback((delay: number) => {
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void doFetchRef.current();
    }, delay);
  }, []);

  const doFetch = useCallback(async () => {
    if (!enabled || !ext || disposedRef.current) return;
    const myUri = uriRef.current;
    const myPath = path;

    // No server for this language means the answer is permanently empty, and an
    // empty list is indistinguishable from "still indexing" — say which it is.
    if (!getLspClient().isRunning(ext)) {
      setSymbols([]);
      setError(`No language server is running for .${ext} files.`);
      setLoading(false);
      return;
    }

    // Content-hash guard: identical snapshot + settled result ? reuse cache,
    // skip the language server entirely.
    const model = monaco.editor.getModel(monaco.Uri.parse(myUri));
    const snapshot = model && !model.isDisposed() ? model.getValue() : null;
    const cached = symbolCache.get(myPath);
    if (cached && cached.settled && cached.snapshot !== null && cached.snapshot === snapshot) {
      setSymbols(cached.symbols);
      setLoading(false);
      return;
    }

    setLoading(true);
    try {
      const res = await getLspClient().getDocumentSymbolsTyped(ext, myUri);
      if (disposedRef.current || uriRef.current !== myUri) return;
      const list = sanitizeSymbols(res);
      if (list.length > 0) retryRef.current = 0;
      setError(null);

      // Re-snapshot after the await - content may have changed mid-flight.
      const modelNow = monaco.editor.getModel(monaco.Uri.parse(myUri));
      const snapshotNow = modelNow && !modelNow.isDisposed() ? modelNow.getValue() : null;
      symbolCache.set(myPath, {
        snapshot: snapshotNow,
        symbols: list,
        settled: list.length > 0 || retryRef.current >= MAX_RETRIES,
      });
      trimCache();

      setSymbols(list);
      if (list.length === 0 && retryRef.current < MAX_RETRIES && !disposedRef.current) {
        retryRef.current += 1;
        scheduleFetch(RETRY_DELAY_MS);
      }
    } catch (e) {
      if (disposedRef.current || uriRef.current !== myUri) return;
      symbolCache.delete(myPath);
      setSymbols([]);
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (!disposedRef.current) setLoading(false);
    }
  }, [enabled, ext, path, scheduleFetch]);

  doFetchRef.current = doFetch;

  useEffect(() => {
    disposedRef.current = false;
    retryRef.current = 0;
    setError(null);

    // Optimistic hydration from a previous consumer's cache.
    const cached = symbolCache.get(path);
    if (cached) setSymbols(cached.symbols);

    scheduleFetch(FETCH_DEBOUNCE_MS);

    // Live content tracking: attach to the existing model, or wait for it to
    // be created (@monaco-editor/react creates models asynchronously).
    const disposables: monaco.IDisposable[] = [];
    const attachToModel = (m: monaco.editor.ITextModel) => {
      disposables.push(m.onDidChangeContent(() => scheduleFetch(FETCH_DEBOUNCE_MS)));
    };
    const target = monaco.editor.getModel(monaco.Uri.parse(uri));
    if (target && !target.isDisposed()) {
      attachToModel(target);
    } else {
      disposables.push(
        monaco.editor.onDidCreateModel((m) => {
          if (m.uri.toString() === uri) attachToModel(m);
        }),
      );
    }

    return () => {
      disposedRef.current = true;
      for (const d of disposables) d.dispose();
      if (timerRef.current) {
        clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [path, uri, enabled, scheduleFetch]);

  return { symbols, loading, error };
}
