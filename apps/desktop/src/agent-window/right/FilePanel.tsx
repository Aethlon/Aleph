import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { invoke, convertFileSrc } from '@tauri-apps/api/core';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowLeftIcon as ArrowLeft01Icon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CheckCircleIcon,
  FileIcon as File01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
  PulseIcon,
  TreeStructureIcon,
  WarningCircleIcon as Alert02Icon,
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';
import { getLanguage, highlightText } from '../../components/chat-code-lezer';
import { Loader } from '../../packages/motion';
import {
  agentLspView,
  type AgentLspDiagnosticsResult,
  type AgentLspResult,
  type AgentLspSymbol,
} from '../../lib/api/agentLsp';
import { diagnosticTone, flattenSymbols, isPathInsideRoot, symbolKindLabel } from './fileLsp';
import './file-panel.css';
import './file-lsp.css';

interface FindFilesResult {
  files?: string[];
}

interface ReadFileResult {
  path?: string;
  content?: string;
  total_lines?: number;
  truncated?: boolean;
}

const LANG_BY_EXT: Record<string, string> = {
  ts: 'ts', tsx: 'tsx', js: 'js', jsx: 'jsx', mjs: 'js', cjs: 'js',
  rs: 'rust', py: 'python', go: 'go', java: 'java', c: 'c', h: 'c',
  cpp: 'cpp', hpp: 'cpp', cc: 'cpp', cs: 'cs', rb: 'ruby', php: 'php',
  swift: 'swift', kt: 'kotlin', scala: 'scala', dart: 'dart', lua: 'lua',
  sh: 'shell', bash: 'shell', zsh: 'shell', ps1: 'powershell', psm1: 'powershell',
  json: 'json', jsonc: 'json', yaml: 'yaml', yml: 'yaml', toml: 'toml',
  css: 'css', scss: 'scss', less: 'less', html: 'html', htm: 'html',
  md: 'markdown', mdx: 'markdown', sql: 'sql', xml: 'xml', svg: 'xml',
  vue: 'html', svelte: 'html', proto: 'protobuf', dockerfile: 'dockerfile',
  r: 'r', julia: 'julia', hs: 'haskell', ex: 'elixir', exs: 'elixir',
  erl: 'erlang', clj: 'clojure', cmake: 'cmake', diff: 'diff', patch: 'diff',
};

const IMAGE_EXT = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif']);

function ext(path: string): string {
  const name = path.split(/[\\/]/).pop() ?? path;
  const idx = name.lastIndexOf('.');
  return idx >= 0 ? name.slice(idx + 1).toLowerCase() : '';
}

function absolute(root: string, path: string): string {
  if (/^([a-zA-Z]:[\\/]|\\\\|\/)/.test(path)) return path;
  const sep = root.includes('\\') ? '\\' : '/';
  return `${root.replace(/[\\/]+$/, '')}${sep}${path.replace(/^[\\/]+/, '')}`;
}

type Line = { text: string; cls: string }[];

function toLines(nodes: ReturnType<typeof highlightText>): Line[] {
  const lines: Line[] = [[]];
  for (const node of nodes) {
    if (node.kind === 'break') {
      lines.push([]);
    } else {
      lines[lines.length - 1].push({ text: node.value, cls: node.cls });
    }
  }
  return lines;
}

type FileLspOp = 'symbols' | 'diagnostics';

type FileLspState =
  | { op: FileLspOp; status: 'loading' }
  | { op: FileLspOp; status: 'ready'; result: AgentLspResult }
  | { op: FileLspOp; status: 'error'; message: string; scope: boolean };

/**
 * Lezer highlighting is synchronous and scales with the source length. The
 * backend caps a preview at 3,000 lines but not at a byte size, so one huge
 * file would still freeze the dock. Past this bound the preview stays plain
 * text - every line is still readable, none of it is tokenised.
 */
export const MAX_HIGHLIGHT_CHARS = 512 * 1024;

function errorText(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : typeof cause === 'string' ? cause : '';
  return text.trim() || 'The language server did not answer.';
}

function countLabel(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`;
}

function DiagnosticsView({
  result,
  onJump,
}: {
  result: AgentLspDiagnosticsResult;
  onJump: (line: number) => void;
}) {
  const { summary } = result;
  return (
    <>
      <div className="haw-file-lsp-chips">
        <span data-tone="error">{countLabel(summary.error_count, 'error', 'errors')}</span>
        <span data-tone="warning">{countLabel(summary.warning_count, 'warning', 'warnings')}</span>
        {summary.info_count > 0 && <span data-tone="info">{countLabel(summary.info_count, 'info', 'info')}</span>}
        {summary.hint_count > 0 && <span data-tone="hint">{countLabel(summary.hint_count, 'hint', 'hints')}</span>}
        <span data-tone={result.confirmed ? 'confirmed' : 'pending'}>
          {result.confirmed ? 'Confirmed' : 'Not confirmed'}
        </span>
      </div>

      {!result.confirmed && (
        <p className="haw-file-lsp-note">
          {result.state || 'The language server has not confirmed this file yet.'} Results may be
          incomplete or stale.
        </p>
      )}

      {result.diagnostics.length === 0 ? (
        result.confirmed ? (
          <div className="haw-file-lsp-state haw-file-lsp-state--ok" role="status">
            <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
            <span>No diagnostics reported.</span>
          </div>
        ) : (
          <div className="haw-file-lsp-state" role="status">
            <PhosphorIcon icon={PulseIcon} size={15} strokeWidth={1.8} color="currentColor" />
            <span>Waiting for the language server to publish diagnostics.</span>
          </div>
        )
      ) : (
        <ul className="haw-file-lsp-list">
          {result.diagnostics.map((diagnostic, index) => (
            <li key={`${diagnostic.line}:${diagnostic.character}:${index}`}>
              <button
                type="button"
                className="haw-file-lsp-row"
                onClick={() => onJump(diagnostic.line)}
                title={`Jump to line ${diagnostic.line}, column ${diagnostic.character}`}
              >
                <span className="haw-file-lsp-kind" data-tone={diagnosticTone(diagnostic.severity)}>
                  {diagnostic.severity}
                </span>
                <span className="haw-file-lsp-label">
                  {diagnostic.line}:{diagnostic.character}
                </span>
                <span className="haw-file-lsp-message">{diagnostic.message}</span>
                {(diagnostic.source || diagnostic.code) && (
                  <span className="haw-file-lsp-source">
                    {diagnostic.source}
                    {diagnostic.code ? ` (${diagnostic.code})` : ''}
                  </span>
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

function SymbolsView({
  symbols,
  onJump,
}: {
  symbols: AgentLspSymbol[];
  onJump: (line: number) => void;
}) {
  const flat = useMemo(() => flattenSymbols(symbols), [symbols]);

  if (flat.length === 0) {
    return (
      <div className="haw-file-lsp-state" role="status">
        <PhosphorIcon icon={TreeStructureIcon} size={15} strokeWidth={1.8} color="currentColor" />
        <span>No symbols reported for this file.</span>
      </div>
    );
  }

  return (
    <ul className="haw-file-lsp-list">
      {flat.map(({ symbol, depth }, index) => (
        <li key={`${symbol.name}:${symbol.line}:${symbol.character}:${index}`}>
          <button
            type="button"
            className="haw-file-lsp-row"
            style={{ paddingLeft: 8 + depth * 14 }}
            onClick={() => onJump(symbol.line)}
            title={symbol.detail || symbol.name}
          >
            <span className="haw-file-lsp-kind" data-tone="symbol">
              {symbolKindLabel(symbol.kind)}
            </span>
            <span className="haw-file-lsp-name">{symbol.name}</span>
            {symbol.detail && <span className="haw-file-lsp-source">{symbol.detail}</span>}
            <span className="haw-file-lsp-label">L{symbol.line}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

function FileLspPanel({
  state,
  onClose,
  onJump,
}: {
  state: FileLspState;
  onClose: () => void;
  onJump: (line: number) => void;
}) {
  const title = state.op === 'diagnostics' ? 'Diagnostics' : 'Symbols';
  return (
    <section className="haw-file-lsp" aria-label={title}>
      <div className="haw-file-lsp-head">
        <span className="haw-file-lsp-title">{title}</span>
        {state.status === 'loading' && (
          <span className="haw-file-lsp-meta">
            <Loader size="xs" gap={2} />
            asking…
          </span>
        )}
        {state.status === 'ready' && state.result.op === 'symbols' && (
          <span className="haw-file-lsp-meta">on demand</span>
        )}
        {state.status === 'ready' && state.result.op === 'diagnostics' && (
          <span className="haw-file-lsp-meta">
            {state.result.confirmed ? 'confirmed' : 'unconfirmed'}
          </span>
        )}
        <button
          type="button"
          className="haw-icon-btn"
          aria-label={`Close ${title.toLowerCase()}`}
          title="Close"
          onClick={onClose}
        >
          <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.9} color="currentColor" />
        </button>
      </div>
      <div className="haw-file-lsp-body">
        {state.status === 'loading' && (
          <div className="haw-file-lsp-state" role="status">
            <span>Asking the shared language server…</span>
          </div>
        )}
        {state.status === 'error' && (
          <div className="haw-file-lsp-state haw-file-lsp-state--error" role="alert">
            <PhosphorIcon icon={Alert02Icon} size={15} strokeWidth={1.8} color="currentColor" />
            <span>{state.message}</span>
            {state.scope && <small>Only files inside this thread's checkout are in scope.</small>}
          </div>
        )}
        {state.status === 'ready' && state.result.op === 'diagnostics' && (
          <DiagnosticsView result={state.result} onJump={onJump} />
        )}
        {state.status === 'ready' && state.result.op === 'symbols' && (
          <SymbolsView symbols={state.result.symbols} onJump={onJump} />
        )}
        {state.status === 'ready' &&
          state.result.op !== 'diagnostics' &&
          state.result.op !== 'symbols' && (
            <div className="haw-file-lsp-state" role="status">
              <span>No supported view for this response.</span>
            </div>
          )}
      </div>
    </section>
  );
}

/**
 * Open file — search the thread's checkout and preview a file without leaving
 * the agent window. Read-only by design: the editor in the main window remains
 * the place that writes, this is the place that answers "what did it change?".
 */
export default function FilePanel({
  root,
  projectPath,
  initialPath,
  targetKey,
  onOpenInIde,
}: {
  root: string;
  /** Base project for per-project preferences. `root` stays the checkout, so
   *  diagnostics/symbols are still read from the worktree the agent wrote. */
  projectPath?: string | null;
  initialPath?: string | null;
  /** Bumped when the same path is targeted twice; without it a re-open keeps
   *  showing the file list. */
  targetKey?: number;
  onOpenInIde?: (path: string) => void;
}) {
  const [query, setQuery] = useState('');
  const [files, setFiles] = useState<string[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(initialPath ?? null);
  const [content, setContent] = useState<string | null>(null);
  const [totalLines, setTotalLines] = useState(0);
  const [truncated, setTruncated] = useState(false);
  const [reading, setReading] = useState(false);
  const [readError, setReadError] = useState<string | null>(null);
  const [lines, setLines] = useState<Line[] | null>(null);
  const searchSeq = useRef(0);
  const readSeq = useRef(0);
  const [lsp, setLsp] = useState<FileLspState | null>(null);
  const [pinnedLine, setPinnedLine] = useState<number | null>(null);
  const lspSeq = useRef(0);
  const codeRef = useRef<HTMLDivElement>(null);
  const fileListRef = useRef<HTMLDivElement>(null);
  const [activeRow, setActiveRow] = useState(0);

  const runSearch = useCallback(
    async (text: string) => {
      const seq = ++searchSeq.current;
      setSearching(true);
      try {
        const res = await invoke<FindFilesResult>('agent_find_files', {
          sandboxRoot: root,
          pattern: text.trim() ? `*${text.trim()}*` : '*',
          maxResults: 80,
        });
        if (seq !== searchSeq.current) return;
        const next = (res.files ?? []).filter((f) => !f.endsWith('/') && !f.endsWith('\\'));
        setFiles(next);
        setSearchError(null);
      } catch (e) {
        if (seq !== searchSeq.current) return;
        setSearchError(e instanceof Error ? e.message : String(e));
      } finally {
        if (seq === searchSeq.current) setSearching(false);
      }
    },
    [root],
  );

  useEffect(() => {
    if (selected) return;
    const id = window.setTimeout(() => void runSearch(query), 160);
    return () => window.clearTimeout(id);
  }, [query, runSearch, selected]);

  const openFile = useCallback(
    async (path: string) => {
      // Any in-flight LSP answer belongs to the previous file; invalidate it
      // before the preview switches so a late response cannot paint here.
      lspSeq.current += 1;
      // Same for the file read itself: clicking A then B must never let A's
      // slower answer overwrite B's content.
      const readToken = ++readSeq.current;
      setLsp(null);
      setPinnedLine(null);
      setSelected(path);
      setContent(null);
      setLines(null);
      setReadError(null);
      // Images are served through the asset protocol; reading them as UTF-8
      // text would fail before the preview ever rendered.
      if (IMAGE_EXT.has(ext(path))) {
        setReading(false);
        return;
      }
      setReading(true);
      try {
        const res = await invoke<ReadFileResult | string>('agent_read_file', {
          sandboxRoot: root,
          path,
          maxLines: 3000,
        });
        if (readToken !== readSeq.current) return;
        const body = typeof res === 'string' ? res : res.content ?? '';
        const bodyLines = body.split('\n').length;
        setContent(body);
        setTotalLines(typeof res === 'string' ? bodyLines : res.total_lines ?? bodyLines);
        setTruncated(typeof res === 'string' ? false : Boolean(res.truncated));
      } catch (e) {
        if (readToken !== readSeq.current) return;
        setReadError(e instanceof Error ? e.message : String(e));
      } finally {
        if (readToken === readSeq.current) setReading(false);
      }
    },
    [root],
  );

  useEffect(() => {
    if (initialPath) void openFile(initialPath);
    // Only react to a new explicit target; a manual pick must not be undone.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initialPath, targetKey]);

  const language = selected ? LANG_BY_EXT[ext(selected)] ?? '' : '';
  const isImage = selected ? IMAGE_EXT.has(ext(selected)) : false;
  // The un-highlighted fallback is re-split on every render otherwise: opening
  // the LSP panel or pinning a line would rebuild the whole 3,000-line array.
  const rawLines = useMemo(() => (content === null ? [] : content.split('\n')), [content]);

  useEffect(() => {
    setActiveRow(0);
  }, [files]);

  // A listbox is one tab stop with arrow-key movement inside it; without this
  // the file list was a listbox in name only (every row tabbable, no arrows).
  const onFileListKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (files.length === 0) return;
    const current = Math.min(activeRow, files.length - 1);
    let next: number | null = null;
    if (event.key === 'ArrowDown') next = Math.min(files.length - 1, current + 1);
    else if (event.key === 'ArrowUp') next = Math.max(0, current - 1);
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = files.length - 1;
    if (next === null) return;
    event.preventDefault();
    setActiveRow(next);
    fileListRef.current
      ?.querySelectorAll<HTMLButtonElement>('.haw-file-row')
      [next]?.focus();
  };

  useEffect(() => {
    if (!content || !language || isImage || content.length > MAX_HIGHLIGHT_CHARS) {
      setLines(null);
      return;
    }
    let active = true;
    void getLanguage(language).then((lang) => {
      if (!active) return;
      setLines(lang ? toLines(highlightText(content, lang)) : null);
    });
    return () => {
      active = false;
    };
  }, [content, language, isImage]);

  // A worktree switch is a different checkout: a result fetched for the old
  // root must never be shown against the new one.
  useEffect(() => {
    lspSeq.current += 1;
    setLsp(null);
    setPinnedLine(null);
  }, [root]);

  const runLsp = useCallback(
    async (op: FileLspOp) => {
      if (!selected) return;
      if (!isPathInsideRoot(root, selected)) {
        lspSeq.current += 1;
        setLsp({
          op,
          status: 'error',
          scope: true,
          message: 'This file is outside the thread checkout.',
        });
        return;
      }
      const seq = ++lspSeq.current;
      setLsp({ op, status: 'loading' });
      try {
        // `root` is the checkout (the diagnostic target). `projectPath` is the
        // base project, used only to resolve the automatic-install policy, so a
        // worktree does not inherit another project's setting.
        const result = await agentLspView({
          sandboxRoot: root,
          projectPath,
          path: selected,
          op,
        });
        if (seq !== lspSeq.current) return;
        setLsp({ op, status: 'ready', result });
      } catch (cause) {
        if (seq !== lspSeq.current) return;
        setLsp({ op, status: 'error', scope: false, message: errorText(cause) });
      }
    },
    [root, projectPath, selected],
  );

  const toggleLsp = useCallback(
    (op: FileLspOp) => {
      if (lsp?.op === op) {
        lspSeq.current += 1;
        setLsp(null);
        return;
      }
      void runLsp(op);
    },
    [lsp?.op, runLsp],
  );

  const scrollToLine = useCallback((line: number) => {
    setPinnedLine(line);
    const target = codeRef.current?.querySelector<HTMLElement>(`[data-line="${line}"]`);
    try {
      target?.scrollIntoView({ block: 'center' });
    } catch {
      /* jsdom and older webviews: the highlight still marks the line */
    }
  }, []);

  const imageSrc = useMemo(
    () => (selected && isImage ? convertFileSrc(absolute(root, selected)) : null),
    [selected, isImage, root],
  );

  if (selected) {
    return (
      <div className="haw-file-panel">
        <div className="haw-file-head">
          <button
            type="button"
            className="haw-icon-btn"
            title="Back to files"
            onClick={() => {
              lspSeq.current += 1;
              readSeq.current += 1;
              setLsp(null);
              setPinnedLine(null);
              setSelected(null);
              setContent(null);
              setLines(null);
              setReadError(null);
            }}
          >
            <PhosphorIcon icon={ArrowLeft01Icon} size={15} strokeWidth={1.8} color="currentColor" />
          </button>
          <span className="haw-file-path" title={selected}>
            {selected}
          </span>
          {!isImage && (
            <>
              <button
                type="button"
                className={`haw-icon-btn${lsp?.op === 'symbols' ? ' haw-active' : ''}`}
                title="Symbols from the shared language server"
                aria-label="Symbols"
                aria-pressed={lsp?.op === 'symbols'}
                onClick={() => toggleLsp('symbols')}
              >
                <PhosphorIcon icon={TreeStructureIcon} size={14} strokeWidth={1.8} color="currentColor" />
              </button>
              <button
                type="button"
                className={`haw-icon-btn${lsp?.op === 'diagnostics' ? ' haw-active' : ''}`}
                title="Diagnostics from the shared language server"
                aria-label="Diagnostics"
                aria-pressed={lsp?.op === 'diagnostics'}
                onClick={() => toggleLsp('diagnostics')}
              >
                <PhosphorIcon icon={PulseIcon} size={14} strokeWidth={1.8} color="currentColor" />
              </button>
            </>
          )}
          {onOpenInIde && (
            <button
              type="button"
              className="haw-icon-btn"
              title="Open in the IDE"
              aria-label="Open in the IDE"
              onClick={() => onOpenInIde(selected)}
            >
              <PhosphorIcon icon={ArrowUpRight01Icon} size={15} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
        </div>
        {lsp && <FileLspPanel state={lsp} onClose={() => toggleLsp(lsp.op)} onJump={scrollToLine} />}
        {reading && <div className="haw-right-muted">Reading…</div>}
        {readError && <div className="haw-right-error" role="alert">{readError}</div>}
        {imageSrc && !reading && !readError && (
          <div className="haw-file-image">
            <img src={imageSrc} alt={selected} />
          </div>
        )}
        {content !== null && !isImage && (
          <div ref={codeRef} className="haw-file-code" role="region" aria-label={`${selected} contents`}>
            {lines
              ? lines.map((line, i) => (
                  <div
                    key={i}
                    className={`haw-file-line${pinnedLine === i + 1 ? ' is-lsp-target' : ''}`}
                    data-line={i + 1}
                  >
                    <span className="haw-file-lineno">{i + 1}</span>
                    <span className="haw-file-linetext">
                      {line.map((token, j) => (
                        <span key={j} className={token.cls}>{token.text}</span>
                      ))}
                    </span>
                  </div>
                ))
              : content !== null &&
                rawLines.map((line, i) => (
                  <div
                    key={i}
                    className={`haw-file-line${pinnedLine === i + 1 ? ' is-lsp-target' : ''}`}
                    data-line={i + 1}
                  >
                    <span className="haw-file-lineno">{i + 1}</span>
                    <span className="haw-file-linetext">{line || '\u00a0'}</span>
                  </div>
                ))}
          </div>
        )}
        {(truncated || (content && totalLines > 0)) && !isImage && (
          <div className="haw-file-foot">
            {totalLines > 0 ? `${totalLines.toLocaleString()} lines` : ''}
            {truncated ? ' · truncated at 3,000' : ''}
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="haw-file-panel">
      <div className="haw-file-search">
        <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.8} color="currentColor" />
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search files…"
          aria-label="Search files"
          autoFocus
        />
        <button
          type="button"
          className="haw-icon-btn"
          title="Refresh"
          onClick={() => void runSearch(query)}
          disabled={searching}
        >
          <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
      </div>

      {searchError && <div className="haw-right-error" role="alert">{searchError}</div>}

      <div
        ref={fileListRef}
        className="haw-file-list"
        role="listbox"
        aria-label="Project files"
        onKeyDown={onFileListKeyDown}
      >
        {files.map((file, index) => (
          <button
            key={file}
            type="button"
            role="option"
            aria-selected={index === activeRow}
            tabIndex={index === activeRow ? 0 : -1}
            className="haw-file-row"
            onClick={() => void openFile(file)}
            onFocus={() => setActiveRow(index)}
            title={file}
          >
            <PhosphorIcon icon={File01Icon} size={14} strokeWidth={1.6} color="currentColor" />
            <span className="haw-file-row-name">{file.split(/[\\/]/).pop()}</span>
            <span className="haw-file-row-dir">{file.split(/[\\/]/).slice(0, -1).join('/')}</span>
          </button>
        ))}
        {!searching && files.length === 0 && (
          <div className="haw-right-muted">No files match “{query}”.</div>
        )}
      </div>
    </div>
  );
}
