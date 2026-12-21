import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CodeIcon,
  TreeStructureIcon as HierarchyIcon,
  ChatsIcon as MessageMultiple01Icon,
} from '@phosphor-icons/react';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import GraphView from '../../features/memory/GraphView';
import {
  graphNotesApi,
  type GraphNote,
  type GraphNoteDraft,
  type GraphNoteStatus,
} from '../../lib/api/graphNotes';
import './graph-panel.css';

export interface GraphPanelProps {
  /** The project root. The worktree is deliberately not used: the Vanta index
   *  is per project and a worktree graph would be empty. */
  dir: string;
  initialMode?: 'code' | 'vanta';
  searchTarget?: { query: string };
  /** Hand a note to the thread composer so the agent replies in context. */
  onAskAgent?: (note: GraphNote) => void;
  onOpenFile?: (path: string, line?: number) => void;
}

/**
 * GraphPanel — the right dock's logic map.
 *
 * Two graphs over the same index:
 *
 * * **Code** (`graph_symbols`): every symbol is a node, edges are the real
 *   calls/imports. This is the "how does this work, what breaks" view.
 * * **Vanta** (`graph_overview`): communities collapsed to modules, the
 *   architecture view the memory panel already uses.
 *
 * Notes are owned here, not in `GraphView`: the canvas marker and the inspector
 * read one array, and a note written by the agent while this panel is open
 * arrives through `haru:graph-notes-changed` instead of a poll.
 */
interface GraphStageEvent {
  dir: string;
  stage: string;
  status: string;
  detail?: string | null;
}

/** One spelling for a project path, so an event filter cannot miss on case or separators. */
const sameProject = (a: string, b: string): boolean =>
  a.trim().replace(/[\\/]+/g, '/').replace(/\/+$/, '').toLowerCase()
  === b.trim().replace(/[\\/]+/g, '/').replace(/\/+$/, '').toLowerCase();

export default function GraphPanel({ dir, initialMode = 'code', searchTarget, onAskAgent, onOpenFile }: GraphPanelProps) {
  const [mode, setMode] = useState<'code' | 'vanta'>(initialMode);
  useEffect(() => {
    if (searchTarget) setMode('code');
  }, [searchTarget]);
  const [notes, setNotes] = useState<GraphNote[]>([]);
  /** Kept apart so a successful notes read cannot erase a bootstrap failure. */
  const [bootError, setBootError] = useState<string | null>(null);
  const [notesError, setNotesError] = useState<string | null>(null);
  const [indexError, setIndexError] = useState<string | null>(null);
  const [stage, setStage] = useState<{ status: string; detail: string | null } | null>(null);
  const [indexing, setIndexing] = useState(false);
  const [slowIndex, setSlowIndex] = useState(false);
  const [epoch, setEpoch] = useState(0);
  const [bootstrapNonce, setBootstrapNonce] = useState(0);
  const [version, setVersion] = useState(0);

  // Vanta is in-memory per process. On app restart the store is on disk but no
  // service is open, so `graph_symbols` answers "no vanta service" even though
  // the project is indexed. Opening the service (and restoring the world) is a
  // fast disk read; a full reindex is not.
  useEffect(() => {
    let alive = true;
    const timers: number[] = [];
    const deadline = window.setTimeout(() => {
      if (alive) setBootError('Opening the Vanta index is taking longer than expected.');
    }, 12_000);
    invoke<{
      stages?: Array<{ stage: string; status: string; detail?: string | null }>;
      index?: { files?: number };
    }>('vanta_bootstrap', { dir, readOnly: false })
      .then((world) => {
        window.clearTimeout(deadline);
        if (!alive) return;
        setBootError(null);
        // Seed the stage from bootstrap so a graph build that started before
        // this listener was attached still reads as "building", not "empty".
        const graphStage = world?.stages?.find((entry) => entry.stage === 'graph');
        if (graphStage) {
          setStage({ status: graphStage.status, detail: graphStage.detail ?? null });
        } else setStage(null);
        setEpoch((value) => value + 1);
        // One delayed read catches a pipeline that had not written its first
        // batch when bootstrap returned. It is deliberately conditional: a
        // project that is already indexed must not have its viewport reset by
        // a timer after the user has started panning. The stage listener below
        // owns the rest.
        const building = graphStage?.status === 'running' || (world?.index?.files ?? 0) === 0;
        if (building) {
          timers.push(window.setTimeout(() => {
            if (alive) setEpoch((value) => value + 1);
          }, 2500));
        }
      })
      .catch((cause) => {
        window.clearTimeout(deadline);
        if (alive) {
          setBootError(`Graph index unavailable: ${cause instanceof Error ? cause.message : String(cause)}`);
        }
      });
    return () => {
      alive = false;
      window.clearTimeout(deadline);
      for (const timer of timers) window.clearTimeout(timer);
    };
  }, [dir, bootstrapNonce]);

  useEffect(() => {
    let alive = true;
    graphNotesApi
      .list(dir, { limit: 500 })
      .then((rows) => {
        if (!alive) return;
        setNotes(rows);
        setNotesError(null);
      })
      .catch((e) => {
        if (alive) setNotesError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [dir, version]);

  // The agent window does not initialise `haruStore`'s indexing listeners, so
  // the graph panel listens to the pipeline itself. `indexing-stage` carries the
  // project directory, the stage and the status; the graph stage's completion
  // is the one that means "the canvas can now draw more than an empty index".
  useEffect(() => {
    let alive = true;
    let unlisten: UnlistenFn | undefined;
    void listen<GraphStageEvent>('indexing-stage', (event) => {
      const payload = event.payload;
      if (!alive || !payload || payload.stage !== 'graph' || !sameProject(payload.dir, dir)) return;
      setStage({ status: payload.status, detail: payload.detail ?? null });
      if (payload.status === 'complete') {
        setIndexError(null);
        setEpoch((value) => value + 1);
      } else if (payload.status === 'failed') {
        setIndexError(payload.detail ?? 'the graph index failed to build');
        setEpoch((value) => value + 1);
      }
    })
      .then((off) => {
        if (alive) unlisten = off;
        else off();
      })
      .catch(() => {
        // No Tauri bridge (tests, plain web): the bootstrap retries still run.
      });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [dir]);

  // The agent writes through the `vanta` tool, not through this component, so
  // the backend emits one event from every mutation path.
  useEffect(() => {
    let alive = true;
    let unlisten: UnlistenFn | undefined;
    void listen('haru:graph-notes-changed', () => setVersion((v) => v + 1))
      .then((off) => {
        if (alive) unlisten = off;
        else off();
      })
      .catch(() => {
        // No Tauri bridge (tests, plain web) is not an error worth surfacing.
      });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  const addNote = useCallback(
    async (draft: GraphNoteDraft) => {
      const note = await graphNotesApi.add(dir, draft);
      setNotes((prev) => [note, ...prev.filter((row) => row.id !== note.id)]);
      return note;
    },
    [dir],
  );

  const setNoteStatus = useCallback(
    async (id: number, status: GraphNoteStatus) => {
      const updated = await graphNotesApi.setStatus(dir, id, status);
      setNotes((prev) =>
        prev.map((row) => (row.id === id ? updated ?? { ...row, status } : row)),
      );
    },
    [dir],
  );

  const removeNote = useCallback(
    async (id: number) => {
      await graphNotesApi.remove(dir, id);
      setNotes((prev) => prev.filter((row) => row.id !== id));
    },
    [dir],
  );

  const reindex = useCallback(async () => {
    setIndexing(true);
    setBootError(null);
    setIndexError(null);
    setStage(null);
    try {
      // Reindex opens the service if bootstrap did not; the graph read after it
      // is therefore valid even on the "no vanta service" path.
      await invoke('vanta_reindex', { dir });
      setEpoch((value) => value + 1);
    } catch (cause) {
      setBootError(`Index failed: ${cause instanceof Error ? cause.message : String(cause)}`);
    } finally {
      setIndexing(false);
    }
  }, [dir]);

  const clearAndRetry = useCallback(() => {
    setBootError(null);
    setIndexError(null);
    setEpoch((value) => value + 1);
    // A failed bootstrap is the common cause of "no vanta service"; retrying
    // the read alone would produce the same error. Open the service again.
    setBootstrapNonce((value) => value + 1);
  }, []);

  const stageRunning = stage?.status === 'running';
  const showProgress = indexing || stageRunning;
  useEffect(() => {
    setSlowIndex(false);
    if (!showProgress) return;
    const timer = window.setTimeout(() => setSlowIndex(true), 12_000);
    // Poll readOnly status so a stage that completed before the event listener
    // attached (or finished quietly in the background) never sticks the banner.
    let active = true;
    const poll = window.setInterval(() => {
      void invoke<{ stages?: Array<{ stage: string; status: string; detail?: string | null }> }>(
        'vanta_bootstrap',
        { dir, readOnly: true },
      )
        .then((world) => {
          if (!active) return;
          const next = world?.stages?.find((entry) => entry.stage === 'graph');
          if (next && next.status !== 'running') {
            setStage({ status: next.status, detail: next.detail ?? null });
            if (next.status === 'complete') {
              setIndexError(null);
              setEpoch((v) => v + 1);
            }
          } else if (!next) {
            setStage(null);
          }
        })
        .catch(() => {});
    }, 3500);
    return () => {
      active = false;
      window.clearTimeout(timer);
      window.clearInterval(poll);
    };
  }, [dir, showProgress, bootstrapNonce]);
  const error = bootError ?? notesError ?? indexError;

  const openCount = useMemo(() => notes.filter((note) => note.status === 'open').length, [notes]);

  const switcher = (
    <div className="haw-graph-mode-wrap">
      <div className="haw-graph-mode" role="group" aria-label="Graph source">
        <button
          type="button"
          data-active={mode === 'code'}
          aria-pressed={mode === 'code'}
          onClick={() => setMode('code')}
          title="Symbols and their dependencies — what breaks when this changes"
        >
          <PhosphorIcon icon={CodeIcon} size={11} strokeWidth={1.8} />
          Symbols
        </button>
        <button
          type="button"
          data-active={mode === 'vanta'}
          aria-pressed={mode === 'vanta'}
          onClick={() => setMode('vanta')}
          title="Vanta communities — how the project is organised"
        >
          <PhosphorIcon icon={HierarchyIcon} size={11} strokeWidth={1.8} />
          Modules
        </button>
      </div>
      {openCount > 0 && (
        <span
          className="haw-graph-open"
          title={`${openCount} open note${openCount === 1 ? '' : 's'} in this project`}
        >
          <PhosphorIcon icon={MessageMultiple01Icon} size={10} strokeWidth={1.8} />
          {openCount}
        </span>
      )}
    </div>
  );

  return (
    <div className="haw-graph-panel">
      <GraphView
        key={epoch}
        dir={dir}
        mode={mode}
        searchTarget={searchTarget}
        modeSwitcher={switcher}
        notes={notes}
        onAddNote={addNote}
        onSetNoteStatus={setNoteStatus}
        onDeleteNote={removeNote}
        onAskAgent={onAskAgent}
        onOpenFile={onOpenFile}
        onReindex={reindex}
        buildState={
          showProgress
            ? { running: true, phase: stage?.detail ?? 'building the graph' }
            : stage?.status === 'failed'
              ? { running: false, phase: 'graph failed', error: stage?.detail ?? 'the graph index failed to build' }
              : null
        }
      />
      {showProgress && (
        <div
          className="haw-graph-progress"
          role="progressbar"
          aria-valuetext={stageRunning ? 'Building the project graph' : 'Indexing the project graph'}
        >
          <div className="haw-graph-progress-label">
            {slowIndex ? 'Indexing is still running. You can explore any graph data already available.' : stageRunning
              ? `${stage?.detail ?? 'Building the graph'} for ${dir}… the graph appears as soon as the stage lands.`
              : `Indexing ${dir}… the first pass can take a minute.`}
          </div>
          <div className="haw-graph-progress-track">
            <div className="haw-graph-progress-fill" />
          </div>
        </div>
      )}
      {error && (
        <div className="haw-graph-error" role="alert">
          <span className="haw-graph-error-text">{error}</span>
          <button type="button" onClick={clearAndRetry} title="Ask the service again">
            Retry
          </button>
        </div>
      )}
    </div>
  );
}
