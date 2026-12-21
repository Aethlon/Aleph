import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  BookOpenIcon as BookOpen01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import {
  vantaMemoryRecall,
  vantaMemoryTree,
  vantaNotesList,
  vantaNotesSync,
  type VantaMemory,
  type VantaMemoryCount,
  type VantaNote,
  type VantaNoteSyncReport,
} from '../lib/api/vantaKnowledge';

/**
 * The Knowledge tab: what the agent remembers and what it wrote down about the
 * code. Memories are the durable, scoped facts; notes are the commit-able
 * `.vanta/notes` prose. Both are read from the project database.
 *
 * The tab never mints a memory or a note itself. It shows what the agent wrote
 * and offers the one write the person owns here: importing note edits from the
 * markdown review surface back into the database.
 */

type KnowledgeView = 'memories' | 'notes';

export default function KnowledgeTab({ dir }: { dir: string }) {
  const [view, setView] = useState<KnowledgeView>('memories');
  const [query, setQuery] = useState('');
  const [appliedQuery, setAppliedQuery] = useState('');
  const [memories, setMemories] = useState<VantaMemory[]>([]);
  const [tree, setTree] = useState<VantaMemoryCount[]>([]);
  const [notes, setNotes] = useState<VantaNote[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [syncReport, setSyncReport] = useState<VantaNoteSyncReport | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [nextMemories, nextTree, nextNotes] = await Promise.all([
        vantaMemoryRecall(dir, appliedQuery || undefined, undefined, 'repo', 50),
        vantaMemoryTree(dir),
        vantaNotesList(dir, undefined, appliedQuery || undefined, 50),
      ]);
      setMemories(nextMemories);
      setTree(nextTree);
      setNotes(nextNotes);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }, [dir, appliedQuery]);

  useEffect(() => {
    void load();
  }, [load]);

  const sync = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    setSyncReport(null);
    try {
      const report = await vantaNotesSync(dir);
      setSyncReport(report);
      setNotes(report.notes);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const memoryCounts = useMemo(
    () => tree.reduce((sum, row) => sum + row.count, 0),
    [tree],
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-[var(--border-subtle)] px-3 py-2 text-[11px] text-[var(--text-tertiary)]">
        <PhosphorIcon
          icon={BookOpen01Icon}
          size={12}
          strokeWidth={1.8}
          color="currentColor"
          className="text-[var(--text-faint)]"
        />
        <div role="tablist" aria-label="Knowledge view" className="flex items-center gap-1">
          {(['memories', 'notes'] as const).map((item) => (
            <button
              key={item}
              type="button"
              role="tab"
              aria-selected={view === item}
              onClick={() => setView(item)}
              className={
                view === item
                  ? 'rounded-[var(--radius-button)] bg-[var(--bg-active)] px-2 py-0.5 font-medium text-[var(--text-main)]'
                  : 'rounded-[var(--radius-button)] px-2 py-0.5 transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]'
              }
            >
              {item === 'memories' ? `Memories (${memoryCounts})` : `Notes (${notes.length})`}
            </button>
          ))}
        </div>
        <form
          className="ml-2 flex items-center gap-1"
          onSubmit={(event) => {
            event.preventDefault();
            setAppliedQuery(query.trim());
          }}
        >
          <PhosphorIcon icon={Search01Icon} size={11} strokeWidth={1.8} color="currentColor" />
          <input
            aria-label="Search knowledge"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="filter…"
            spellCheck={false}
            className="w-[140px] bg-transparent text-[11px] text-[var(--text-main)] outline-none placeholder:text-[var(--text-faint)]"
          />
        </form>
        <button
          type="button"
          onClick={() => void load()}
          disabled={loading}
          className="ml-auto inline-flex items-center gap-1 rounded-[var(--radius-button)] px-2 py-0.5 transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]"
        >
          <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} color="currentColor" />
          Refresh
        </button>
        {view === 'notes' && (
          <button
            type="button"
            onClick={() => void sync()}
            disabled={busy}
            className="inline-flex items-center gap-1 rounded-[var(--radius-button)] border border-[var(--border-subtle)] px-2 py-0.5 text-[var(--text-main)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            {busy ? 'Syncing…' : 'Sync edits'}
          </button>
        )}
      </div>

      {error && (
        <div role="alert" className="flex items-start gap-1.5 border-b border-[var(--border-subtle)] px-3 py-2 text-[11px] text-[var(--danger)]">
          <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.8} color="currentColor" className="mt-0.5 shrink-0" />
          <span>{error}</span>
        </div>
      )}
      {syncReport && (
        <div className="border-b border-[var(--border-subtle)] px-3 py-1.5 text-[10px] text-[var(--text-tertiary)]">
          Imported {syncReport.imported}, updated {syncReport.updated}, unchanged{' '}
          {syncReport.unchanged}, conflicts {syncReport.conflicts}, skipped {syncReport.skipped}.
        </div>
      )}

      {loading ? (
        <Notice text="Reading the project's knowledge…" />
      ) : view === 'memories' ? (
        <MemoryList memories={memories} />
      ) : (
        <NoteList notes={notes} />
      )}
    </div>
  );
}

function MemoryList({ memories }: { memories: VantaMemory[] }) {
  if (memories.length === 0) {
    return (
      <Notice
        title="No memories match"
        text="The agent writes durable facts with vanta_memory. Ask it to remember a decision, a constraint or a lesson."
      />
    );
  }
  return (
    <ul aria-label="Vanta memories" className="min-h-0 flex-1 overflow-y-auto">
      {memories.map((memory) => (
        <li
          key={memory.id}
          data-testid="knowledge-memory"
          className="border-b border-[var(--border-subtle)] px-3 py-2"
        >
          <div className="flex items-center gap-2 text-[10px]">
            <span className="rounded-[var(--radius-sm)] bg-[var(--bg-active)] px-1.5 py-0.5 font-medium text-[var(--text-main)]">
              {memory.kind}
            </span>
            <span className="text-[var(--text-faint)]">{memory.scope}</span>
            {memory.stale_reason && (
              <span className="text-[var(--warning)]" title={memory.stale_reason}>
                stale
              </span>
            )}
            <span className="ml-auto font-mono text-[9px] text-[var(--text-faint)]">
              {Math.round(memory.confidence * 100)}%
            </span>
          </div>
          <p className="mt-1 text-[11px] leading-[1.55] text-[var(--text-main)]">{memory.text}</p>
          {memory.links.length > 0 && (
            <div className="mt-1 flex flex-wrap gap-1 text-[9px] text-[var(--text-tertiary)]">
              {memory.links.map((link) => (
                <span key={`${link.target_kind}:${link.target_id}:${link.relation}`} className="rounded-[var(--radius-sm)] border border-[var(--border-subtle)] px-1 py-0.5">
                  {link.target_id}
                </span>
              ))}
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

function NoteList({ notes }: { notes: VantaNote[] }) {
  if (notes.length === 0) {
    return (
      <Notice
        title="No notes match"
        text="The agent writes commit-able notes with vanta_note. They are exported under .vanta/notes."
      />
    );
  }
  return (
    <ul aria-label="Vanta notes" className="min-h-0 flex-1 overflow-y-auto">
      {notes.map((note) => (
        <li
          key={note.id}
          data-testid="knowledge-note"
          data-stale={note.stale ? 'true' : 'false'}
          className="border-b border-[var(--border-subtle)] px-3 py-2"
        >
          <div className="flex items-center gap-2 text-[10px]">
            <span className="font-mono text-[var(--text-faint)]">#{note.id}</span>
            <span className="font-medium text-[var(--text-main)]">{note.kind}</span>
            <span className="font-mono text-[var(--text-tertiary)]">{note.file}</span>
            {note.symbol && <span className="text-[var(--text-faint)]">{note.symbol}</span>}
            {note.stale && (
              <span className="ml-auto text-[var(--warning)]" title={note.stale_reason ?? 'source changed'}>
                stale
              </span>
            )}
          </div>
          <p className="mt-1 text-[11px] leading-[1.55] text-[var(--text-main)]">{note.body}</p>
        </li>
      ))}
    </ul>
  );
}

function Notice({ title, text }: { title?: string; text: string }) {
  return (
    <div className="flex h-full items-center justify-center px-8">
      <div className="max-w-[320px] text-center text-[11px] text-[var(--text-tertiary)]">
        {title && <p className="mb-1 text-[12px] font-medium text-[var(--text-main)]">{title}</p>}
        <p className="leading-[1.6]">{text}</p>
      </div>
    </div>
  );
}

