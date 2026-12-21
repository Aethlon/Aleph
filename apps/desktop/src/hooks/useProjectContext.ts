// Project-level context: everything the IDE can know about a project WITHOUT a
// file being open.
//
// The bug this replaces: indexing was already kicked off by `selectProject`,
// but every surface the user could actually *see* waited for a file click —
// the language servers were started by `registerLspProviders` (MonacoEditor,
// one file at a time), the Problems panel only filled once a server published
// diagnostics, `set_active_file` was never called at all, and there was no
// project-scoped symbol query. So "open a project" showed an inert tree.
//
// This hook is the single project-open entry point for that work. Per-file
// surfaces (breadcrumbs, the document outline) stay lazy: they need a URI.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useHaruStore } from '../store/haruStore';
import { useStore, lspAutoInstallFor, useLspSettings } from '../store';
import { getLspClient, type WorkspaceSymbol } from '../lib/lsp/lspClient';
import { lspPolicyTarget } from '../lib/lsp/autoInstallPolicy';
import { useLspStore } from '../lib/lsp/lspStore';
import { generateRepoContext } from '../lib/api/orchestrator';
import { getIndexerDump, getIndexerStats, setActiveFile } from '../lib/api/indexer';

export type ProjectContextPhase = 'idle' | 'loading' | 'ready' | 'error';

export interface ProjectLanguageServer {
  ext: string;
  state: 'starting' | 'running' | 'unavailable';
}

export interface ProjectContextState {
  projectPath: string;
  /** Overall phase of the project-open pipeline (index ? repo scan ? servers). */
  phase: ProjectContextPhase;
  error: string | null;
  /** haruStore's indexing mirror, re-read here so the panel can label it. */
  indexing: boolean;
  indexPhase: string;
  /** Populated from the last completed index run, or from the live index db. */
  files: number;
  symbols: number;
  /** 'idle' before the first scan, then scanning ? ready | error. */
  repoContext: 'idle' | 'scanning' | 'ready' | 'error';
  repoError: string | null;
  servers: ProjectLanguageServer[];
  /** Re-run everything that failed to load. */
  retry: () => void;
}

/** Languages are discovered from the index itself, so a language the user has
 *  no server for is simply absent - no static list to drift out of date. */
const LANG_SAMPLE_LIMIT = 500;
const MAX_PREWARM = 8;

function extOf(filePath: string): string {
  return (/\.([A-Za-z0-9]+)$/.exec(filePath)?.[1] ?? '').toLowerCase();
}

/** The indexer reports progress under several labels; all of them mean "busy". */
function isIndexingStatus(status: string): boolean {
  return status === 'indexing' || status === 'starting' || status === 'Active'
    || status === 'Scanning project';
}

interface IndexSnapshot {
  files: number;
  symbols: number;
  exts: string[];
}

/**
 * Counts and languages for `dir`, read from the index database. Deliberately
 * total: a project that has not been indexed yet has no database, and "no rows"
 * is the correct answer there, not a failure - the counts fill in when the run
 * that is already in flight reports back.
 */
async function readIndexSnapshot(dir: string): Promise<IndexSnapshot> {
  const [stats, dump] = await Promise.all([
    getIndexerStats(dir).catch(() => null),
    getIndexerDump(dir, '', LANG_SAMPLE_LIMIT).catch(() => null),
  ]);
  const exts: string[] = [];
  const seen = new Set<string>();
  for (const row of dump?.files ?? []) {
    const ext = extOf(row.path ?? '');
    if (!ext || seen.has(ext)) continue;
    seen.add(ext);
    exts.push(ext);
    if (exts.length >= MAX_PREWARM) break;
  }
  return { files: stats?.files ?? 0, symbols: stats?.symbols ?? 0, exts };
}

/**
 * Start (or restart) the language servers of `dir` and report what came up.
 *
 * Goes through `lspStore` rather than the raw client: the store is what the
 * editor's "language server running" indicator and Settings read, so a prewarm
 * that bypassed it would start processes nobody can see. Failures are
 * per-extension and non-fatal - a missing binary must not stop the other
 * languages, and the file-open path retries it anyway.
 */
async function warmServers(
  exts: string[],
  onState: (servers: ProjectLanguageServer[]) => void,
): Promise<void> {
  const lsp = useLspStore.getState();
  const states = new Map<string, ProjectLanguageServer['state']>(
    exts.map((ext) => [ext, 'starting']),
  );
  const publish = () => onState(exts.map((ext) => ({ ext, state: states.get(ext) ?? 'starting' })));
  publish();

  for (const ext of exts) {
    try {
      await lsp.startServer(ext);
      states.set(ext, 'running');
    } catch {
      states.set(ext, 'unavailable');
    }
    publish();
  }
}

/**
 * Move the client onto `dir`, discarding the previous project's servers. Kept
 * separate from starting them: only a project switch (or a retry) may tear a
 * server down, never an index run finishing.
 */
async function retargetWorkspace(dir: string): Promise<void> {
  const lsp = useLspStore.getState();
  for (const ext of [...lsp.serverStatuses.keys()]) {
    try { await lsp.stopServer(ext); } catch { /* the new root starts its own */ }
  }
  await getLspClient().setWorkspaceRoot(dir);
  // Project-local `.haru/lsp.json` entries are only in the registry when the
  // read carries the workspace root. Re-read here, after the root moved, so a
  // project override is startable without a window reload.
  await getLspClient().refreshConfigs();
}

/**
 * Resolve once the language registry is loaded. `LspStore.init()` fetches the
 * server configs asynchronously, and a prewarm that ran before it finished would
 * find no config for any extension and report every language as unavailable —
 * with nothing left to retry it on. Push-based, not polled.
 */
function whenLspReady(): Promise<void> {
  if (useLspStore.getState().initialized) return Promise.resolve();
  return new Promise((resolve) => {
    const unsub = useLspStore.subscribe((s) => {
      if (!s.initialized) return;
      unsub();
      resolve();
    });
  });
}

/**
 * Project-open context pipeline. Mount once, near the shell root.
 *
 * `repoContextStatus` lives in the app slice (written by the dir-update
 * pipeline in `terminalStore`), so it is read from there rather than duplicated;
 * this hook adds the missing half - an explicit request + a retry - plus the
 * panel-facing phase the status bar chip never had.
 */
export function useProjectContext(projectPath: string | null): ProjectContextState {
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const indexVersion = useHaruStore((s) => s.indexVersion);
  const repoContextStatus = useStore((s) => s.repoContextStatus);
  const repoContextError = useStore((s) => s.repoContextError);

  const [files, setFiles] = useState(0);
  const [symbols, setSymbols] = useState(0);
  const [servers, setServers] = useState<ProjectLanguageServer[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  // Which project the client is pointed at, and which of its languages already
  // have a server. Doubles as the StrictMode guard: the two non-idempotent steps
  // below (start indexing, scan the repo) must not run twice for one open.
  const warmedRef = useRef<{ path: string; exts: Set<string> }>({ path: '', exts: new Set() });

  /* Project switch (or an explicit retry): retarget the workspace and load
     everything that depends on the project identity. */
  useEffect(() => {
    if (!projectPath) {
      warmedRef.current = { path: '', exts: new Set() };
      setServers([]);
      setFiles(0);
      setSymbols(0);
      setError(null);
      return;
    }
    if (warmedRef.current.path === projectPath) return;
    warmedRef.current = { path: projectPath, exts: new Set() };

    let cancelled = false;
    const store = useHaruStore.getState();
    const app = useStore.getState();

    // 1. Indexing. `selectProject` and the shell's project effect already ask
    //    for it; only step in when nothing is running for this project, so a
    //    re-mount does not restart a live index. Read from the store rather than
    //    the render value - subscribing to it here would re-run the whole
    //    pipeline every time the index flips state.
    if (!isIndexingStatus(store.indexingStatus)) void store.startIndexing();

    // 2. Repo context. The dir-update pipeline fires this too, but it
    //    short-circuits when currentDir is unchanged (a project reopened from
    //    the hub) and it has no retry - so "ready" is requested explicitly.
    if (app.repoContextStatus === 'idle') {
      app.setRepoContextStatus('scanning');
      app.setRepoContextError(null);
      void generateRepoContext(projectPath)
        .then(() => { if (!cancelled) useStore.getState().setRepoContextStatus('ready'); })
        .catch((e: unknown) => {
          if (cancelled) return;
          useStore.getState().setRepoContextError(String(e));
          useStore.getState().setRepoContextStatus('error');
        });
    }

    // 3. Index counts + the project's languages, then a server for each.
    void (async () => {
      try {
        await retargetWorkspace(projectPath);
        // The setting can be overridden per project; the policy follows the
        // project, not the window, so it is re-applied before anything starts.
        // `projectPath` is the editor/server root (the worktree for an
        // ephemeral handoff); the preference is read from `policyRoot` when the
        // current project carries one, and the checkout root is registered
        // separately so the base entry is not overwritten.
        const lspClient = getLspClient();
        if (typeof lspClient.setAutoInstallAllowed === 'function') {
          const current = useHaruStore.getState().currentProject;
          const target = lspPolicyTarget(
            current?.path === projectPath ? current : { path: projectPath },
          );
          lspClient.setAutoInstallAllowed(
            lspAutoInstallFor(useLspSettings.getState(), target.policyPath),
            target.registerRoot,
          );
        }
        // Start the backend file watcher for the project on its own, before any
        // language is known. It is what carries an on-disk edit (an agent write,
        // a save from another tool) into a running server; tying it to a
        // non-empty index meant a brand-new project never got one. Idempotent
        // per directory, so the index-completion pass below does not repeat it.
        void getLspClient().watchWorkspace(projectPath);
        const snap = await readIndexSnapshot(projectPath);
        if (cancelled) return;
        warmedRef.current.exts = new Set(snap.exts);
        setFiles(snap.files);
        setSymbols(snap.symbols);
        if (snap.exts.length === 0) return;
        await whenLspReady();
        if (cancelled) return;
        await warmServers(snap.exts, (next) => { if (!cancelled) setServers(next); });
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();

    return () => { cancelled = true; };
  }, [projectPath, attempt]);

  /* After every completed index run: refresh the counts and start a server for
     any language the run revealed. A running server is never restarted here.
     `indexProjectPath` is the gate: the indexer's events carry no directory, so
     a completion for a project this window never asked to index is ignored. */
  const ownIndexRun = useHaruStore((s) => s.indexProjectPath === projectPath);
  useEffect(() => {
    if (!projectPath || indexVersion === 0 || !ownIndexRun) return;
    if (warmedRef.current.path !== projectPath) return;
    let cancelled = false;
    void (async () => {
      try {
        const snap = await readIndexSnapshot(projectPath);
        if (cancelled) return;
        setFiles(snap.files);
        setSymbols(snap.symbols);
        const fresh = snap.exts.filter((ext) => !warmedRef.current.exts.has(ext));
        warmedRef.current.exts = new Set(snap.exts);
        if (fresh.length === 0) return;
        await whenLspReady();
        if (cancelled) return;
        await warmServers(fresh, (next) => {
          if (!cancelled) setServers((prev) => [...prev, ...next.filter((s) => !prev.some((p) => p.ext === s.ext))]);
        });
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();
    return () => { cancelled = true; };
  }, [projectPath, indexVersion, ownIndexRun]);

  const retry = useCallback(() => {
    setError(null);
    // Clearing the warmed marker makes the project effect redo the whole
    // pipeline - retarget, recount, restart - rather than just the counts.
    warmedRef.current = { path: '', exts: new Set() };
    setAttempt((n) => n + 1);
    void useHaruStore.getState().startIndexing();
  }, []);

  const indexing = isIndexingStatus(indexingStatus);

  const phase = useMemo<ProjectContextPhase>(() => {
    if (error) return 'error';
    if (indexing || repoContextStatus === 'scanning') return 'loading';
    if (files > 0 || repoContextStatus === 'ready') return 'ready';
    return 'idle';
  }, [error, indexing, repoContextStatus, files]);

  return {
    projectPath: projectPath ?? '',
    phase,
    error,
    indexing,
    indexPhase,
    files,
    symbols,
    repoContext: repoContextStatus,
    repoError: repoContextError,
    servers,
    retry,
  };
}

/**
 * Tell the indexer which file the user is looking at. The backend lifts that
 * file to the front of the queue (`IndexerManager::set_active_file`); nothing
 * in the frontend ever called it, so the active file was indexed in
 * name-sorted order like every other file.
 *
 * Subscribed rather than selected: a tab switch must not re-render the project
 * context, it only has to reach the indexer.
 */
export function useActiveFileSignal(): void {
  useEffect(() => {
    let current: string | null = null;
    const push = (path: string | null) => {
      if (!path || path === current) return;
      current = path;
      void setActiveFile(path).catch(() => {});
    };
    const read = (path: string | null) => push(path);

    read(useStore.getState().slidePanelActiveTab);
    const unsub = useStore.subscribe((s) => {
      const tab = s.slidePanelActiveTab;
      const kind = s.slidePanelTabs.find((t) => t.path === tab)?.kind;
      if (kind === 'text') read(tab);
    });
    return () => {
      unsub();
      current = null;
    };
  }, []);
}

export interface WorkspaceSymbolResult {
  query: string;
  symbols: WorkspaceSymbolHit[];
  loading: boolean;
  error: string | null;
  /** Servers that actually answered with rows - 0 while they are all silent. */
  searched: number;
}

/** A workspace symbol with its URI resolved to a local path. */
export interface WorkspaceSymbolHit extends WorkspaceSymbol {
  path: string;
}

const SYMBOL_DEBOUNCE_MS = 220;

/** Inverse of monacoSetup's pathToUri, for the paths LSP replies with. */
export function pathFromUri(uri: string): string {
  return uri
    .replace(/^file:\/\/\/?/, '')
    .replace(/^\/([A-Za-z]:)/, '$1')
    .replace(/%20/g, ' ')
    .replace(/%23/g, '#');
}

/**
 * Project-scoped `workspace/symbol` search across every running server. Kept
 * out of the components so the same debounce + abort + state machine backs the
 * file tree's search box and anything else that needs project symbols.
 */
export function useWorkspaceSymbols(query: string): WorkspaceSymbolResult {
  const [symbols, setSymbols] = useState<WorkspaceSymbolHit[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [searched, setSearched] = useState(0);
  // Pushed by lspStore on every start/exit/restart - no polling, so a server
  // that comes up while the user is typing is picked up by the next query.
  const serverStatuses = useLspStore((s) => s.serverStatuses);
  const exts = useMemo(
    () => [...serverStatuses.entries()].filter(([, st]) => st.running).map(([ext]) => ext),
    [serverStatuses],
  );

  const q = query.trim();
  useEffect(() => {
    if (q.length < 2) {
      setSymbols([]);
      setError(null);
      setLoading(false);
      setSearched(0);
      return;
    }

    let cancelled = false;
    setLoading(true);
    const timer = setTimeout(() => {
      void (async () => {
        const client = getLspClient();
        const answers = await Promise.all(
          exts.map((ext) => client.workspaceSymbols(ext, q).catch(() => [] as WorkspaceSymbol[])),
        );
        if (cancelled) return;
        const merged = answers.flat();
        // A server that rejects workspace/symbol (many do not implement it)
        // answers empty, which is indistinguishable from "no matches" — the
        // count of non-responders is what lets the UI say which it is.
        const answered = answers.filter((a) => a.length > 0).length;
        setSymbols(merged.map((s) => ({ ...s, path: pathFromUri(s.uri) })));
        setSearched(answered);
        setError(exts.length === 0 ? 'No language server is running for this project yet.' : null);
        setLoading(false);
      })();
    }, SYMBOL_DEBOUNCE_MS);

    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [q, exts]);

  return { query: q, symbols, loading, error, searched };
}
