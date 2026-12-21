import { useEffect, useState } from 'react';
import { ArrowClockwiseIcon, FloppyDiskIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { formatJson, parseJsonObject, starterSourceFor } from './model';
import type { RendererProps } from './rendererTypes';

export default function SandboxRenderer({
  artifact,
  source,
  state,
  readOnly,
  saving,
  onChangeSource,
  onSaveSource,
  onSaveState,
  includeStateEditor = false,
}: RendererProps & { includeStateEditor?: boolean }) {
  const [nonce, setNonce] = useState(0);
  const [stateDraft, setStateDraft] = useState(() => formatJson(state));
  const [stateError, setStateError] = useState<string | null>(null);
  const [stateNotice, setStateNotice] = useState<string | null>(null);

  useEffect(() => {
    setStateDraft(formatJson(state));
    setStateError(null);
    setStateNotice(null);
  }, [artifact.id, artifact.version, state]);

  const previewDoc = source.trim() ? source : starterSourceFor('prototype');

  const applyState = async () => {
    if (readOnly) return;
    const parsed = parseJsonObject(stateDraft);
    if (!parsed.ok) {
      setStateError(parsed.error);
      setStateNotice(null);
      return;
    }
    setStateError(null);
    await onSaveState(parsed.value);
    setStateNotice('State saved.');
  };

  return (
    <div className="haru-artifact-split">
      <section className="haru-artifact-pane" aria-label="Sandboxed preview">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Sandboxed preview</span>
          <div className="haru-artifact-inline-actions">
            <span className="haru-artifact-badge haru-artifact-badge-muted">allow-scripts only</span>
            <button
              type="button"
              className="haru-artifact-btn"
              onClick={() => setNonce((value) => value + 1)}
              aria-label="Refresh preview"
            >
              <PhosphorIcon icon={ArrowClockwiseIcon} size={14} strokeWidth={1.7} color="currentColor" />
              Refresh
            </button>
          </div>
        </header>
        <div className="haru-artifact-pane-body haru-artifact-preview-body">
          <iframe
            key={`${artifact.id}-${nonce}`}
            className="haru-artifact-iframe"
            data-testid="artifact-sandbox-iframe"
            title="Artifact sandboxed preview"
            sandbox="allow-scripts"
            srcDoc={previewDoc}
          />
        </div>
      </section>
      <section className="haru-artifact-pane" aria-label="Artifact source">
        <header className="haru-artifact-pane-head">
          <span className="haru-artifact-pane-title">Source</span>
          {!readOnly && (
            <button
              type="button"
              className="haru-artifact-btn haru-artifact-btn-primary"
              onClick={() => void onSaveSource()}
              disabled={saving}
            >
              <PhosphorIcon icon={FloppyDiskIcon} size={14} strokeWidth={1.7} color="currentColor" />
              {saving ? 'Saving…' : 'Save'}
            </button>
          )}
        </header>
        <div className={`haru-artifact-pane-body${includeStateEditor ? ' haru-artifact-editor-stack' : ''}`}>
          <textarea
            className="haru-artifact-textarea"
            aria-label="Artifact source editor"
            value={source}
            readOnly={readOnly}
            spellCheck={false}
            onChange={(event) => onChangeSource(event.target.value)}
          />
          {includeStateEditor && (
            <div className="haru-artifact-state-editor">
              <div className="haru-artifact-state-editor-head">
                <span className="haru-artifact-pane-title">State JSON</span>
                {!readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-btn"
                    onClick={() => void applyState()}
                    disabled={saving}
                  >
                    Apply state
                  </button>
                )}
              </div>
              <textarea
                className="haru-artifact-textarea haru-artifact-textarea-short"
                aria-label="Artifact state JSON"
                value={stateDraft}
                readOnly={readOnly}
                spellCheck={false}
                onChange={(event) => {
                  setStateDraft(event.target.value);
                  setStateError(null);
                  setStateNotice(null);
                }}
              />
              {stateError && (
                <p className="haru-artifact-error" role="alert">
                  {stateError}
                </p>
              )}
              {stateNotice && <p className="haru-artifact-muted">{stateNotice}</p>}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
