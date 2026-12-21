import { useEffect, useState } from 'react';
import { Modal } from '../ui/primitives/Modal';
import type { ArtifactCreateInput, ArtifactMode, ArtifactType } from '../../lib/api/artifacts';
import {
  ARTIFACT_TYPE_LABELS,
  ARTIFACT_TYPE_ORDER,
  defaultRendererFor,
  formatJson,
  parseJsonObject,
  rendererOptionsFor,
  starterSourceFor,
  starterStateFor,
} from './model';

export interface CreateArtifactDialogProps {
  open: boolean;
  onClose: () => void;
  projectDir: string | null;
  onCreate: (input: ArtifactCreateInput) => Promise<void>;
}

export default function CreateArtifactDialog({
  open,
  onClose,
  projectDir,
  onCreate,
}: CreateArtifactDialogProps) {
  const [title, setTitle] = useState('Untitled artifact');
  const [type, setType] = useState<ArtifactType>('document');
  const [renderer, setRenderer] = useState(defaultRendererFor('document'));
  const [mode, setMode] = useState<ArtifactMode>('instant');
  const [source, setSource] = useState(starterSourceFor('document'));
  const [stateText, setStateText] = useState(formatJson(starterStateFor('document')));
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open) return;
    setTitle('Untitled artifact');
    setType('document');
    setRenderer(defaultRendererFor('document'));
    setMode('instant');
    setSource(starterSourceFor('document'));
    setStateText(formatJson(starterStateFor('document')));
    setError(null);
    setSubmitting(false);
  }, [open]);

  const chooseType = (next: ArtifactType) => {
    setType(next);
    setRenderer(defaultRendererFor(next));
    setSource(starterSourceFor(next));
    setStateText(formatJson(starterStateFor(next)));
    setError(null);
  };

  const submit = async () => {
    const trimmed = title.trim();
    if (!trimmed) {
      setError('Give the artifact a title.');
      return;
    }
    const parsed = parseJsonObject(stateText);
    if (!parsed.ok) {
      setError(`Starter state is not valid JSON: ${parsed.error}`);
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await onCreate({
        title: trimmed,
        type,
        renderer,
        mode,
        project_dir: projectDir,
        source,
        state: parsed.value,
      });
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause ?? 'Could not create artifact.'));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Modal open={open} onClose={onClose} title="New artifact" size="lg" ariaLabel="New artifact">
      <form
        className="haru-artifact-create-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <label className="haru-artifact-field">
          <span>Title</span>
          <input
            type="text"
            aria-label="Artifact title"
            value={title}
            onChange={(event) => setTitle(event.target.value)}
            autoFocus
          />
        </label>

        <div className="haru-artifact-form-grid">
          <label className="haru-artifact-field">
            <span>Type</span>
            <select
              aria-label="Artifact type"
              value={type}
              onChange={(event) => chooseType(event.target.value as ArtifactType)}
            >
              {ARTIFACT_TYPE_ORDER.map((entry) => (
                <option key={entry} value={entry}>
                  {ARTIFACT_TYPE_LABELS[entry]}
                </option>
              ))}
            </select>
          </label>
          <label className="haru-artifact-field">
            <span>Renderer</span>
            <select
              aria-label="Artifact renderer"
              value={renderer}
              onChange={(event) => setRenderer(event.target.value)}
            >
              {rendererOptionsFor(type).map((option) => (
                <option key={option} value={option}>
                  {option}
                </option>
              ))}
            </select>
          </label>
        </div>

        <fieldset className="haru-artifact-mode-fieldset">
          <legend>Mode</legend>
          <label className="haru-artifact-radio">
            <input
              type="radio"
              name="haru-artifact-mode"
              value="instant"
              checked={mode === 'instant'}
              onChange={() => setMode('instant')}
            />
            <span>Instant</span>
          </label>
          <label className="haru-artifact-radio">
            <input
              type="radio"
              name="haru-artifact-mode"
              value="programmable"
              checked={mode === 'programmable'}
              onChange={() => setMode('programmable')}
            />
            <span>Programmable</span>
          </label>
        </fieldset>

        <label className="haru-artifact-field">
          <span>Starter source</span>
          <textarea
            className="haru-artifact-textarea haru-artifact-textarea-short"
            aria-label="Starter source"
            value={source}
            spellCheck={false}
            onChange={(event) => setSource(event.target.value)}
          />
        </label>

        <label className="haru-artifact-field">
          <span>Starter state (JSON)</span>
          <textarea
            className="haru-artifact-textarea haru-artifact-textarea-short"
            aria-label="Starter state JSON"
            value={stateText}
            spellCheck={false}
            onChange={(event) => setStateText(event.target.value)}
          />
        </label>

        {error && (
          <p className="haru-artifact-error" role="alert">
            {error}
          </p>
        )}

        <div className="haru-artifact-dialog-actions">
          <button type="button" className="haru-artifact-btn" onClick={onClose} disabled={submitting}>
            Cancel
          </button>
          <button type="submit" className="haru-artifact-btn haru-artifact-btn-primary" disabled={submitting}>
            {submitting ? 'Creating…' : 'Create artifact'}
          </button>
        </div>
      </form>
    </Modal>
  );
}
