import { useEffect, useMemo, useState } from 'react';
import { FloppyDiskIcon, PlayIcon, PlusIcon, TrashIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { parseMarkdownForArtifact } from '../../components/ArtifactMarkdown';
import { normalizeNotebookCells, type NotebookCell } from './model';
import { runNotebookCode } from './sandboxRunner';
import type { RendererProps } from './rendererTypes';

let cellCounter = 0;

function newCell(kind: NotebookCell['kind']): NotebookCell {
  cellCounter += 1;
  return {
    id: `cell-${Date.now().toString(36)}-${cellCounter}`,
    kind,
    source: kind === 'markdown' ? '' : '',
    output: '',
  };
}

export default function NotebookRenderer({
  artifact,
  state,
  readOnly,
  saving,
  onSaveState,
}: RendererProps) {
  const initial = useMemo(() => normalizeNotebookCells(state), [state]);
  const [cells, setCells] = useState<NotebookCell[]>(initial);
  const [runningId, setRunningId] = useState<string | null>(null);

  useEffect(() => {
    setCells(normalizeNotebookCells(state));
  }, [artifact.id, artifact.version, state]);

  const updateCell = (id: string, patch: Partial<NotebookCell>) => {
    setCells((current) => current.map((cell) => (cell.id === id ? { ...cell, ...patch } : cell)));
  };

  const addCell = (kind: NotebookCell['kind']) => {
    if (readOnly) return;
    setCells((current) => [...current, newCell(kind)]);
  };

  const removeCell = (id: string) => {
    if (readOnly) return;
    setCells((current) => current.filter((cell) => cell.id !== id));
  };

  const runCell = async (cell: NotebookCell) => {
    if (readOnly || runningId) return;
    setRunningId(cell.id);
    updateCell(cell.id, { output: 'Running in sandbox…' });
    try {
      const output = await runNotebookCode(cell.source);
      updateCell(cell.id, { output });
    } catch (cause) {
      updateCell(cell.id, {
        output: cause instanceof Error ? cause.message : 'Sandbox execution failed.',
      });
    } finally {
      setRunningId(null);
    }
  };

  const save = () => {
    void onSaveState({
      ...state,
      cells: cells.map((cell) => ({
        id: cell.id,
        kind: cell.kind,
        source: cell.source,
        ...(cell.kind === 'code' && cell.output ? { output: cell.output } : {}),
      })),
    });
  };

  return (
    <section className="haru-artifact-pane haru-artifact-notebook" aria-label="Notebook">
      <header className="haru-artifact-pane-head">
        <span className="haru-artifact-pane-title">Notebook · {cells.length} cells</span>
        <div className="haru-artifact-inline-actions">
          <button type="button" className="haru-artifact-btn" onClick={() => addCell('markdown')} disabled={readOnly}>
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.8} color="currentColor" />
            Add markdown cell
          </button>
          <button type="button" className="haru-artifact-btn" onClick={() => addCell('code')} disabled={readOnly}>
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.8} color="currentColor" />
            Add code cell
          </button>
          {!readOnly && (
            <button
              type="button"
              className="haru-artifact-btn haru-artifact-btn-primary"
              onClick={save}
              disabled={saving}
            >
              <PhosphorIcon icon={FloppyDiskIcon} size={13} strokeWidth={1.7} color="currentColor" />
              {saving ? 'Saving…' : 'Save notebook'}
            </button>
          )}
        </div>
      </header>
      <div className="haru-artifact-pane-body haru-artifact-notebook-body">
        {cells.length === 0 && (
          <p className="haru-artifact-muted">No cells yet. Add a markdown or code cell to begin.</p>
        )}
        {cells.map((cell, index) => (
          <article key={cell.id} className="haru-artifact-cell" data-kind={cell.kind}>
            <header className="haru-artifact-cell-head">
              <span className="haru-artifact-badge haru-artifact-badge-muted">
                {index + 1} · {cell.kind === 'code' ? 'Code' : 'Markdown'}
              </span>
              <div className="haru-artifact-inline-actions">
                {cell.kind === 'code' && !readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-btn"
                    aria-label={`Run cell ${index + 1}`}
                    onClick={() => void runCell(cell)}
                    disabled={runningId === cell.id}
                  >
                    <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.8} color="currentColor" />
                    {runningId === cell.id ? 'Running…' : 'Run'}
                  </button>
                )}
                {!readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-btn"
                    aria-label={`Delete cell ${index + 1}`}
                    onClick={() => removeCell(cell.id)}
                  >
                    <PhosphorIcon icon={TrashIcon} size={12} strokeWidth={1.7} color="currentColor" />
                    Delete
                  </button>
                )}
              </div>
            </header>
            {cell.kind === 'markdown' && cell.source.trim() && (
              <div className="haru-artifact-cell-preview haru-artifact-markdown">
                {parseMarkdownForArtifact(cell.source)}
              </div>
            )}
            <textarea
              className={`haru-artifact-textarea${cell.kind === 'code' ? ' haru-artifact-textarea-code' : ''}`}
              aria-label={`Cell ${index + 1} source`}
              value={cell.source}
              readOnly={readOnly}
              spellCheck={false}
              rows={cell.kind === 'code' ? 3 : 2}
              onChange={(event) => updateCell(cell.id, { source: event.target.value })}
            />
            {cell.kind === 'code' && (
              <pre className="haru-artifact-cell-output" aria-label={`Cell ${index + 1} output`}>
                {cell.output || 'No output yet.'}
              </pre>
            )}
          </article>
        ))}
      </div>
    </section>
  );
}
