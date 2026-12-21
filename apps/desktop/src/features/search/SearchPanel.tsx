// Workspace Search & Replace - bottom-dock tab (VS Code-style pane).
// Lives in the `terminal-panel` dock slot alongside Terminal / Problems /
// Output / Ports / Debug Console (see BottomDock.tsx).
//
// The search itself streams from the Rust `ws_search` module through
// `SearchController` (lib/api/workspaceSearch.ts): a request id per keystroke,
// ripgrep killed on cancel, hits and counters arriving on the event bus. The
// panel is only the view over that reducer - it never holds a partial result
// set of its own.
//
// Replace runs through `workspace_replace`, which refuses to write outside the
// project root. A buffer with unsaved edits is excluded by default; when the
// user opts in, the write is announced on `agent-stream:file_changed` so the
// existing EditorConflictPrompt decides the outcome with the same
// keep-mine / use-Haru's-version semantics as a harness write - never a silent
// overwrite.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Virtuoso } from 'react-virtuoso';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  MagnifyingGlassIcon as Search01Icon,
  XIcon as Cancel01Icon,
  CaretDownIcon as ArrowDown01Icon,
  ArrowsClockwiseIcon as ReplaceAllIcon,
  WarningCircleIcon as Alert02Icon,
  FileSearchIcon,
  FolderIcon as Folder01Icon,
  TextTIcon as TextIcon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { Loader } from '../../packages/motion';
import {
  DEFAULT_MAX_RESULTS,
  SearchController,
  groupHitsByFile,
  readActiveSelection,
  workspaceReplace,
  workspaceSearchCapabilities,
  type SearchState,
  type WsFileGroup,
  type WsReplaceReport,
  type WsSearchCapabilities,
  type WsSearchHit,
  type WsSearchScope,
  type WsSearchWarning,
} from '../../lib/api/workspaceSearch';
import { readFile, writeFile } from '../../lib/api/files';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import './search-panel.css';

const SEARCH_DEBOUNCE_MS = 200;
const MIN_QUERY_LEN = 2;
const EASE = [0.16, 1, 0.3, 1] as const;

type ScopeKind = 'workspace' | 'files' | 'selection';

interface FlatRow {
  kind: 'file' | 'hit';
  group: WsFileGroup;
  hit?: WsSearchHit;
}

interface SearchOptions {
  regex: boolean;
  caseSensitive: boolean;
  wholeWord: boolean;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Regex source for the active options - mirrors what the backend matches. */
function matcherSource(query: string, opts: SearchOptions): string {
  const src = opts.regex ? query : escapeRegExp(query);
  return opts.wholeWord ? `\\b(?:${src})\\b` : src;
}

function matcherFlags(opts: SearchOptions): string {
  return opts.caseSensitive ? '' : 'i';
}

function parseGlobList(raw: string): string[] {
  return raw.split(',').map((g) => g.trim()).filter((g) => g.length > 0);
}

function splitRelPath(rel: string): { base: string; dir: string } {
  const idx = rel.lastIndexOf('/');
  return idx === -1
    ? { base: rel, dir: '' }
    : { base: rel.slice(idx + 1), dir: rel.slice(0, idx) };
}

function joinRoot(root: string, rel: string): string {
  const sep = root.includes('\\') ? '\\' : '/';
  const trimmed = root.endsWith('/') || root.endsWith('\\') ? root.slice(0, -1) : root;
  return `${trimmed}${sep}${rel.replace(/\//g, sep)}`;
}

function normPath(p: string): string {
  return p.replace(/\//g, '\\').toLowerCase();
}

function flattenGroups(groups: WsFileGroup[], collapsed: Set<string>): FlatRow[] {
  const rows: FlatRow[] = [];
  for (const group of groups) {
    rows.push({ kind: 'file', group });
    if (!collapsed.has(group.file)) {
      for (const hit of group.hits) rows.push({ kind: 'hit', group, hit });
    }
  }
  return rows;
}

/** Warnings worth a dedicated strip, in the order a user would act on them. */
const ACTIONABLE_KINDS = new Set(['permission-denied', 'binary', 'out-of-scope', 'missing']);

function isActionable(w: WsSearchWarning): boolean {
  return w.kind === 'error' || w.kind === 'io' || w.kind === 'walker' || ACTIONABLE_KINDS.has(w.kind);
}

/**
 * Apply one replacement to `hit` inside `content`.
 * Re-runs the matcher at the hit's exact position so `$1`-style capture
 * references expand like the backend does; bails (returns null) when the line
 * no longer matches there, meaning results are stale.
 */
function applySingleReplacement(
  content: string,
  hit: WsSearchHit,
  replacement: string,
  query: string,
  opts: SearchOptions,
): string | null {
  const lines = content.split('\n');
  const li = hit.line - 1;
  if (li < 0 || li >= lines.length) return null;
  const line = lines[li];
  const start = Math.max(0, hit.column - 1);
  try {
    const re = new RegExp(matcherSource(query, opts), matcherFlags(opts));
    const m = re.exec(line.slice(start));
    // A zero-length match cannot be replaced positionally - bail out.
    if (!m || m.index !== 0 || m[0].length === 0) return null;
    const end = start + m[0].length;
    lines[li] = line.slice(0, start) + m[0].replace(re, replacement) + line.slice(end);
    return lines.join('\n');
  } catch {
    return null;
  }
}

export default function SearchPanel() {
  const projectRoot = useHaruStore((s) => s.currentProject?.path);
  const dirtyFiles = useStore((s) => s.dirtyFiles);
  const slidePanelTabs = useStore((s) => s.slidePanelTabs);
  const activeTab = useStore((s) => s.slidePanelActiveTab);

  const [query, setQuery] = useState('');
  const [replacement, setReplacement] = useState('');
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [regexOn, setRegexOn] = useState(false);
  const [wholeWord, setWholeWord] = useState(false);
  const [includeRaw, setIncludeRaw] = useState('');
  const [excludeRaw, setExcludeRaw] = useState('');
  const [replaceOpen, setReplaceOpen] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [scope, setScope] = useState<ScopeKind>('workspace');
  const [capabilities, setCapabilities] = useState<WsSearchCapabilities | null>(null);

  const [state, setState] = useState<SearchState | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [replacing, setReplacing] = useState(false);
  const [regexError, setRegexError] = useState<string | null>(null);

  // Replace All flow: first click runs a dry run whose summary needs an
  // explicit second click ("Confirm replace") to touch disk.
  const [pendingReport, setPendingReport] = useState<WsReplaceReport | null>(null);
  // Rel paths the user has acknowledged having unsaved edits. Per-file, not a
  // boolean: a file that becomes dirty AFTER the acknowledgement is still
  // excluded, so consent cannot be a blanket licence that outlives its premise.
  const [dirtyAck, setDirtyAck] = useState<string[]>([]);
  const [lastFailures, setLastFailures] = useState<WsReplaceReport['failed']>([]);

  // One controller for the panel's lifetime: it owns the live request id, so
  // a re-render can never orphan a running ripgrep.
  const controllerRef = useRef<SearchController | null>(null);
  if (!controllerRef.current) controllerRef.current = new SearchController();
  const controller = controllerRef.current;

  useEffect(() => {
    const unsubscribe = controller.subscribe(setState);
    return () => {
      unsubscribe();
      void controller.dispose();
    };
  }, [controller]);

  // Ask once which engine will run, so a machine without ripgrep is told before
  // the first keystroke rather than after a slow fallback search.
  useEffect(() => {
    let alive = true;
    void workspaceSearchCapabilities()
      .then((c) => {
        if (alive) setCapabilities(c);
      })
      .catch(() => {
        if (alive) setCapabilities(null);
      });
    return () => {
      alive = false;
    };
  }, []);

  const opts: SearchOptions = useMemo(
    () => ({ regex: regexOn, caseSensitive, wholeWord }),
    [regexOn, caseSensitive, wholeWord],
  );

  // Open editors = text tabs only. A `view:` tab or a pdf has nothing to match.
  const openEditorPaths = useMemo(
    () => slidePanelTabs.filter((t) => t.kind === 'text').map((t) => t.path),
    [slidePanelTabs],
  );

  const doSearch = useCallback(async () => {
    const q = query.trim();
    if (!projectRoot || q.length < MIN_QUERY_LEN) {
      controller.reset();
      setRegexError(null);
      return;
    }
    if (regexOn) {
      try {
        new RegExp(matcherSource(q, opts));
        setRegexError(null);
      } catch (e) {
        setRegexError(e instanceof Error ? e.message : 'Invalid regular expression');
        controller.reset();
        return;
      }
    }

    // The scope is resolved here, not in the effect, so a "search in selection"
    // click captures the selection as it was when the search was asked for.
    let scopePayload: WsSearchScope = { kind: 'workspace' };
    let effectiveScope: ScopeKind = scope;
    if (scope === 'files') {
      if (openEditorPaths.length === 0) {
        controller.reset();
        useStore.getState().addNotification('No text editors are open to search.', 'info');
        return;
      }
      scopePayload = { kind: 'files', paths: openEditorPaths };
    } else if (scope === 'selection') {
      const sel = await readActiveSelection();
      if (!sel) {
        controller.reset();
        useStore.getState().addNotification('Select some text in an editor first.', 'info');
        effectiveScope = 'workspace';
        scopePayload = { kind: 'workspace' };
      } else {
        scopePayload = {
          kind: 'selection',
          path: sel.path,
          startLine: sel.startLine,
          endLine: sel.endLine,
          // The buffer, not the file: a selection inside unsaved edits must
          // match what the user is looking at.
          text: sel.text,
        };
      }
    }
    if (effectiveScope !== scope) setScope(effectiveScope);

    setCollapsed(new Set());
    try {
      await controller.start({
        root: projectRoot,
        query: q,
        regex: regexOn || undefined,
        caseSensitive: caseSensitive || undefined,
        wholeWord: wholeWord || undefined,
        includeGlobs: parseGlobList(includeRaw),
        excludeGlobs: parseGlobList(excludeRaw),
        maxResults: DEFAULT_MAX_RESULTS,
        scope: scopePayload,
      });
    } catch (err) {
      console.warn('[SearchPanel] workspace_search_start failed:', err);
    }
  }, [
    projectRoot, query, opts, regexOn, caseSensitive, wholeWord, includeRaw, excludeRaw,
    scope, openEditorPaths, controller,
  ]);

  // Debounced auto-search as the user types (VS Code behavior). The controller
  // cancels the previous request on every start, so a slow search never keeps
  // a core busy after the query moved on.
  useEffect(() => {
    if (query.trim().length < MIN_QUERY_LEN) {
      void controller.cancel();
      controller.reset();
      setRegexError(null);
      return;
    }
    const t = setTimeout(() => void doSearch(), SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(t);
  }, [doSearch, query, controller]);

  // Any input change invalidates a pending dry-run confirmation.
  useEffect(() => {
    setPendingReport(null);
    setDirtyAck([]);
  }, [query, replacement, caseSensitive, regexOn, wholeWord, includeRaw, excludeRaw, projectRoot]);

  const groups = useMemo(
    () => (state ? groupHitsByFile(state.hits) : []),
    [state],
  );
  const totalHits = state?.hits.length ?? 0;
  const truncated = state?.truncated ?? false;
  const maxResults = state?.maxResults ?? DEFAULT_MAX_RESULTS;
  const running = state?.running ?? false;

  // Result files that have unsaved buffers. They are excluded from Replace All
  // unless the user explicitly opts in, and an opted-in write is handed to the
  // editor conflict prompt rather than landing silently.
  const dirtyResultFiles = useMemo(() => {
    if (!projectRoot || dirtyFiles.length === 0) return [];
    const dirtySet = new Set(dirtyFiles.map(normPath));
    return groups
      .map((g) => ({ rel: g.file, abs: joinRoot(projectRoot, g.file) }))
      .filter((f) => dirtySet.has(normPath(f.abs)));
  }, [groups, projectRoot, dirtyFiles]);

  // Dirty result files the user has NOT acknowledged are removed from the write
  // set entirely - a buffer with unsaved edits is never written under.
  const unackedDirtyFiles = useMemo(
    () => dirtyResultFiles.filter((f) => !dirtyAck.includes(f.rel)),
    [dirtyResultFiles, dirtyAck],
  );

  const rows = useMemo(() => flattenGroups(groups, collapsed), [groups, collapsed]);

  const toggleCollapse = useCallback((file: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(file)) next.delete(file);
      else next.add(file);
      return next;
    });
  }, []);

  const openHit = useCallback(async (hit: WsSearchHit) => {
    if (!projectRoot) return;
    const absPath = joinRoot(projectRoot, hit.filePath);
    const { openFile } = useStore.getState();
    await openFile(absPath);
    // MonacoEditor mounts asynchronously after the tab becomes active;
    // dispatch a goto request the editor listens for once ready.
    window.dispatchEvent(new CustomEvent('haru:goto-line', {
      detail: { path: absPath, line: hit.line, column: hit.column },
    }));
  }, [projectRoot]);

  const replaceOne = useCallback(async (group: WsFileGroup, hit: WsSearchHit) => {
    if (!projectRoot) return;
    const absPath = joinRoot(projectRoot, group.file);
    const store = useStore.getState();
    if (store.dirtyFiles.includes(absPath)) {
      // Never splice on disk under an unsaved buffer - send the user to the
      // editor instead so their in-memory copy stays authoritative.
      await store.openFile(absPath);
      store.addNotification('This file has unsaved edits - make the replacement in the editor instead.', 'info');
      return;
    }
    try {
      const content = await readFile(absPath);
      const updated = applySingleReplacement(content, hit, replacement, query.trim(), opts);
      if (updated === null) {
        store.addNotification('Result is stale - re-run the search and try again.', 'info');
        void doSearch();
        return;
      }
      await writeFile(absPath, updated);
      // Keep any clean, already-open tab payload in sync so reopening it
      // doesn't resurrect pre-replace content.
      if (store.slidePanelTabs.some((t) => t.path === absPath)) {
        store.setSlidePanelTabContent(absPath, updated);
      }
      store.addNotification(`Replaced 1 occurrence in ${splitRelPath(group.file).base}`, 'success');
      void doSearch();
    } catch (err) {
      console.warn('[SearchPanel] single replace failed:', err);
      store.addNotification(`Replace failed: ${String(err)}`, 'error');
    }
  }, [projectRoot, replacement, query, opts, doSearch]);

  const handleReplaceAll = useCallback(async () => {
    if (!projectRoot || groups.length === 0) return;
    const store = useStore.getState();
    const base = {
      root: projectRoot,
      query: query.trim(),
      regex: regexOn || undefined,
      caseSensitive: caseSensitive || undefined,
      wholeWord: wholeWord || undefined,
      includeGlobs: parseGlobList(includeRaw),
      // Anything still holding unsaved edits stays out of the write set.
      excludeGlobs: [
        ...parseGlobList(excludeRaw),
        ...unackedDirtyFiles.map((f) => f.rel),
      ],
    };
    setReplacing(true);
    try {
      if (!pendingReport) {
        const report = await workspaceReplace({ ...base, replacement, dryRun: true });
        setPendingReport(report);
        return;
      }
      const report = await workspaceReplace({ ...base, replacement, dryRun: false });
      setLastFailures(report.failed);
      setPendingReport(null);
      setDirtyAck([]);
      // Hand every write to the editor. A clean buffer is refreshed in place by
      // `editorHarnessSync`; one that picked up unsaved edits mid-replace raises
      // the existing conflict prompt and the user picks a side. Either way a
      // buffer is never silently clobbered.
      for (const f of report.files) {
        globalEventBus.emit('agent-stream:file_changed', {
          path: joinRoot(projectRoot, f.path),
          action: 'agent_write',
        });
      }
      store.addNotification(
        report.failed.length > 0
          ? `Replaced ${report.totalReplacements} occurrence(s) — ${report.failed.length} file(s) failed`
          : `Replaced ${report.totalReplacements} occurrence(s) across ${report.files.length} file(s)`,
        report.failed.length > 0 ? 'info' : 'success',
      );
      void doSearch();
    } catch (err) {
      console.warn('[SearchPanel] workspace_replace failed:', err);
      setPendingReport(null);
      store.addNotification('Replace failed - the search backend is unavailable.', 'error');
    } finally {
      setReplacing(false);
    }
  }, [
    projectRoot, groups.length, query, regexOn, caseSensitive, wholeWord, includeRaw,
    excludeRaw, unackedDirtyFiles, pendingReport, replacement, doSearch,
  ]);

  const countLabel = (() => {
    if (!projectRoot) return '';
    if (regexError) return 'bad pattern';
    if (running) return `${state?.matches ?? 0}+ matches`;
    if (totalHits === 0) return state?.error ? '' : 'no results';
    const base = `${totalHits}${truncated ? '+' : ''} result${totalHits === 1 ? '' : 's'} in ${groups.length} file${groups.length === 1 ? '' : 's'}`;
    return truncated ? `${base} — cap of ${maxResults.toLocaleString()} reached` : base;
  })();

  const warnings = (state?.warnings ?? []).filter(isActionable);
  const engineNote = state?.engine === 'walker'
    ? 'ripgrep is not available, so this search used the built-in walker - slower, and it reads .gitignore less precisely.'
    : null;
  const fallbackNote = capabilities && !capabilities.ripgrep
    ? capabilities.fallbackReason ?? 'ripgrep (rg) was not found on PATH.'
    : null;

  const replaceDisabled =
    !projectRoot ||
    groups.length === 0 ||
    replacing ||
    running ||
    replacement.length === 0 ||
    unackedDirtyFiles.length > 0;

  const renderRow = (_index: number, row: FlatRow) => {
    if (row.kind === 'file') {
      const { base, dir } = splitRelPath(row.group.file);
      const isCollapsed = collapsed.has(row.group.file);
      return (
        <button
          type="button"
          className="ws-file-header"
          onClick={() => toggleCollapse(row.group.file)}
          title={row.group.file}
        >
          <span className={`ws-chevron ${isCollapsed ? 'collapsed' : ''}`}>
            <PhosphorIcon icon={ArrowDown01Icon} size={12} strokeWidth={1.5} />
          </span>
          <span className="ws-file-name">{base}</span>
          <span className="ws-file-dir">{dir}</span>
          <span className="ws-file-count">{row.group.hits.length}</span>
        </button>
      );
    }
    const hit = row.hit;
    if (!hit) return null;
    const start = Math.max(0, hit.column - 1);
    const end = Math.max(start, hit.endColumn - 1);
    return (
      <div className="ws-hit" onClick={() => void openHit(hit)}>
        <span className="ws-hit-line">{hit.line}</span>
        <span className="ws-hit-text">
          <span className="ws-hit-seg">{hit.lineText.slice(0, start)}</span>
          <mark className="ws-hit-match">{hit.lineText.slice(start, end)}</mark>
          <span className="ws-hit-seg">{hit.lineText.slice(end)}</span>
        </span>
        {replaceOpen && (
          <button
            type="button"
            className="ws-hit-replace"
            title="Replace this occurrence"
            onClick={(e) => {
              e.stopPropagation();
              void replaceOne(row.group, hit);
            }}
          >
            <PhosphorIcon icon={ReplaceAllIcon} size={11} strokeWidth={1.5} />
          </button>
        )}
      </div>
    );
  };

  return (
    <div className="ws-panel">
      {/* Row 1 - scope chips + query + option toggles + live count */}
      <div className="ws-row ws-row-search">
        <div className="ws-scopes" role="group" aria-label="Search scope">
          <button
            type="button"
            className={`ws-chip ws-scope ${scope === 'workspace' ? 'active' : ''}`}
            title="Search every file in the workspace"
            onClick={() => setScope('workspace')}
          >
            <PhosphorIcon icon={Folder01Icon} size={12} strokeWidth={1.5} />
          </button>
          <button
            type="button"
            className={`ws-chip ws-scope ${scope === 'files' ? 'active' : ''}`}
            title={`Search the ${openEditorPaths.length} open editor${openEditorPaths.length === 1 ? '' : 's'}`}
            onClick={() => setScope('files')}
          >
            <PhosphorIcon icon={FileSearchIcon} size={12} strokeWidth={1.5} />
          </button>
          <button
            type="button"
            className={`ws-chip ws-scope ${scope === 'selection' ? 'active' : ''}`}
            title={
              activeTab
                ? `Search the selection in ${splitRelPath(activeTab).base}`
                : 'Search the text selected in the focused editor'
            }
            onClick={() => setScope('selection')}
          >
            <PhosphorIcon icon={TextIcon} size={12} strokeWidth={1.5} />
          </button>
        </div>
        <div className="ws-input-wrap ws-input-main">
          <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.5} className="ws-input-icon" />
          <input
            className="ws-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                void doSearch();
              } else if (e.key === 'Escape') {
                if (running) void controller.cancel();
                else setQuery('');
              }
            }}
            placeholder="Search"
            spellCheck={false}
            title={`Search across ${projectRoot ? 'the workspace' : '…open a project first'}`}
          />
          {query && (
            <button type="button" className="ws-clear" title="Clear" onClick={() => setQuery('')}>
              <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} />
            </button>
          )}
          <div className="ws-toggles">
            <button
              type="button"
              className={`ws-chip ${caseSensitive ? 'active' : ''}`}
              title="Match case"
              onClick={() => setCaseSensitive((v) => !v)}
            >Aa</button>
            <button
              type="button"
              className={`ws-chip ${regexOn ? 'active' : ''}`}
              title="Use regular expression"
              onClick={() => setRegexOn((v) => !v)}
            >.*</button>
            <button
              type="button"
              className={`ws-chip ${wholeWord ? 'active' : ''}`}
              title="Match whole word"
              onClick={() => setWholeWord((v) => !v)}
            >ab</button>
          </div>
        </div>
        <span className="ws-count">
          {running && <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />}
          {!running && regexError && (
            <span className="ws-count-error" title={regexError}>bad pattern</span>
          )}
          {!running && !regexError && countLabel}
        </span>
        {running && (
          <button
            type="button"
            className="ws-cancel"
            title="Stop this search (kills ripgrep)"
            onClick={() => void controller.cancel()}
          >
            <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.6} />
            <span>Stop</span>
          </button>
        )}
      </div>

      {/* Row 2 - collapsible replace input + Replace All */}
      <div className="ws-row ws-row-replace">
        <button
          type="button"
          className="ws-chevron-btn"
          title={replaceOpen ? 'Hide replace' : 'Show replace'}
          onClick={() => setReplaceOpen((v) => !v)}
        >
          <span className={`ws-chevron ${replaceOpen ? '' : 'collapsed'}`}>
            <PhosphorIcon icon={ArrowDown01Icon} size={13} strokeWidth={1.5} />
          </span>
        </button>
        {replaceOpen && (
          <>
            <div className="ws-input-wrap ws-grow">
              <input
                className="ws-input"
                value={replacement}
                onChange={(e) => setReplacement(e.target.value)}
                placeholder="Replace"
                spellCheck={false}
              />
              {replacement && (
                <button type="button" className="ws-clear" title="Clear" onClick={() => setReplacement('')}>
                  <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} />
                </button>
              )}
            </div>
            <button
              type="button"
              className="ws-ghost-btn"
              disabled={replaceDisabled}
              onClick={() => void handleReplaceAll()}
              title={pendingReport ? 'Confirm replace all' : 'Replace all occurrences'}
            >
              {replacing ? (
                <Loader variant="dots" size={3} gap={2} />
              ) : (
                <>
                  <PhosphorIcon icon={ReplaceAllIcon} size={12} strokeWidth={1.5} />
                  <span>{pendingReport ? 'Confirm replace' : 'Replace All'}</span>
                </>
              )}
            </button>
          </>
        )}
      </div>

      {/* Row 3 - collapsible include/exclude globs + engine badge */}
      <div className="ws-row ws-row-advanced">
        <button
          type="button"
          className="ws-chevron-btn"
          title={advancedOpen ? 'Hide filters' : 'Filter by file patterns'}
          onClick={() => setAdvancedOpen((v) => !v)}
        >
          <span className={`ws-chevron ${advancedOpen ? '' : 'collapsed'}`}>
            <PhosphorIcon icon={ArrowDown01Icon} size={12} strokeWidth={1.5} />
          </span>
          <span className="ws-advanced-label">filters</span>
        </button>
        {advancedOpen && (
          <div className="ws-globs">
            <input
              className="ws-input ws-glob-input"
              value={includeRaw}
              onChange={(e) => setIncludeRaw(e.target.value)}
              placeholder="include, comma-separated globs, e.g. src/**/*.ts"
              spellCheck={false}
            />
            <input
              className="ws-input ws-glob-input"
              value={excludeRaw}
              onChange={(e) => setExcludeRaw(e.target.value)}
              placeholder="exclude, comma-separated globs, e.g. dist, *.lock"
              spellCheck={false}
            />
          </div>
        )}
        <span
          className={`ws-engine ${state?.engine === 'ripgrep' ? 'ok' : 'degraded'}`}
          title={capabilities?.ripgrepVersion ?? fallbackNote ?? 'ripgrep'}
        >
          {state?.engine === 'selection' ? 'selection' : (state?.engine ?? 'ripgrep')}
        </span>
      </div>

      {/* Degraded-engine notice - a slow, less accurate search is never silent */}
      {(fallbackNote || engineNote) && (
        <motion.div
          className="ws-warning"
          initial={{ opacity: 0, y: -4 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.18, ease: EASE }}
        >
          <div className="ws-warning-title">
            <PhosphorIcon icon={Alert02Icon} size={12} strokeWidth={1.6} />
            <span>{engineNote ?? fallbackNote}</span>
          </div>
        </motion.div>
      )}

      {/* Per-file problems the search hit: unreadable, binary, out of scope */}
      {warnings.map((w, i) => (
        <motion.div
          key={`${w.kind}:${w.file ?? i}:${i}`}
          className="ws-warning"
          initial={{ opacity: 0, y: -4 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.18, ease: EASE }}
        >
          <div className="ws-warning-title">
            <PhosphorIcon icon={Alert02Icon} size={12} strokeWidth={1.6} />
            <span>{w.file ? `${w.file} — ${w.message}` : w.message}</span>
          </div>
        </motion.div>
      ))}

      {/* Dirty-buffer warning - unsaved files are skipped by Replace All */}
      {dirtyResultFiles.length > 0 && replaceOpen && (
        <div className="ws-warning">
          <div className="ws-warning-title">
            {dirtyResultFiles.length} result file{dirtyResultFiles.length === 1 ? ' has' : 's have'} unsaved edits
            {' '}— {dirtyResultFiles.length === 1 ? 'it' : 'they'} will be skipped:
          </div>
          <div className="ws-warning-files">
            {dirtyResultFiles.map((f) => splitRelPath(f.rel).base).join(', ')}
          </div>
          <label className="ws-warning-confirm">
            <input
              type="checkbox"
              checked={unackedDirtyFiles.length === 0}
              onChange={(e) => setDirtyAck(e.target.checked ? dirtyResultFiles.map((f) => f.rel) : [])}
            />
            <span>Replace in them too - Haru will ask before touching the buffer</span>
          </label>
        </div>
      )}

      {/* Dry-run summary awaiting confirmation */}
      {pendingReport && (
        <div className="ws-summary">
          {pendingReport.totalReplacements} replacement{pendingReport.totalReplacements === 1 ? '' : 's'}
          {' '}across {pendingReport.files.length} file{pendingReport.files.length === 1 ? '' : 's'} — confirm to write to disk
        </div>
      )}

      {/* Failed files from the last executed replace */}
      {lastFailures.map((f) => (
        <div key={f.path} className="ws-fail-row" title={f.error}>
          <span className="ws-fail-path">{f.path}</span>
          <span className="ws-fail-error">{f.error}</span>
        </div>
      ))}

      {regexError && <div className="ws-error-strip">Invalid regular expression: {regexError}</div>}
      {state?.error && <div className="ws-error-strip">{state.error}</div>}

      {/* Results */}
      <div className="ws-results">
        {!projectRoot ? (
          <div className="ws-empty">Open a project to search across its files.</div>
        ) : query.trim().length < MIN_QUERY_LEN ? (
          <div className="ws-empty">{MIN_QUERY_LEN}+ characters to search across the workspace.</div>
        ) : totalHits === 0 && !running && !state?.error && !regexError ? (
          <div className="ws-empty">
            {state?.cancelled
              ? `Search stopped — ${state.filesScanned.toLocaleString()} file(s) scanned.`
              : `No results for "${query.trim()}".`}
          </div>
        ) : (
          <Virtuoso
            data={rows}
            computeItemKey={(_, row) =>
              row.kind === 'file'
                ? `f:${row.group.file}`
                : `h:${row.group.file}:${row.hit?.line}:${row.hit?.column}`
            }
            itemContent={renderRow}
            style={{ height: '100%' }}
          />
        )}
      </div>

      {/* Live progress footer - files scanned / matches / elapsed */}
      {(running || (state?.done && totalHits > 0)) && state && (
        <div className="ws-progress">
          {running && <Loader variant="dots" size={3} gap={2} style={{ color: 'var(--accent)' }} />}
          <span>
            {state.filesScanned.toLocaleString()} file{state.filesScanned === 1 ? '' : 's'} scanned
          </span>
          <span className="ws-progress-sep">·</span>
          <span>
            {state.matches.toLocaleString()} match{state.matches === 1 ? '' : 'es'}
            {truncated ? ` (capped at ${maxResults.toLocaleString()})` : ''}
          </span>
          {state.elapsedMs > 0 && (
            <>
              <span className="ws-progress-sep">·</span>
              <span>{(state.elapsedMs / 1000).toFixed(2)}s</span>
            </>
          )}
          {state.cancelled && <span className="ws-progress-stopped">stopped</span>}
        </div>
      )}
    </div>
  );
}
