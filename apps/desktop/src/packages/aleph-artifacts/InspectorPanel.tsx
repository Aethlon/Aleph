import { useEffect, useState } from 'react';
import type { ArtifactDetail, ArtifactPatch } from '../../lib/api/artifacts';
import {
  artifactMode,
  formatBytes,
  formatJson,
  formatRelativeTime,
  parseJsonObject,
} from './model';

export interface InspectorPanelProps {
  artifact: ArtifactDetail;
  readOnly: boolean;
  saving: boolean;
  onApplyPatch: (patch: ArtifactPatch) => Promise<void>;
}

export default function InspectorPanel({
  artifact,
  readOnly,
  saving,
  onApplyPatch,
}: InspectorPanelProps) {
  const [patchText, setPatchText] = useState('{}');
  const [patchError, setPatchError] = useState<string | null>(null);
  const [patchNotice, setPatchNotice] = useState<string | null>(null);

  useEffect(() => {
    setPatchText('{}');
    setPatchError(null);
    setPatchNotice(null);
  }, [artifact.id, artifact.version]);

  const applyPatch = async () => {
    if (readOnly) return;
    const parsed = parseJsonObject(patchText);
    if (!parsed.ok) {
      setPatchError(parsed.error);
      setPatchNotice(null);
      return;
    }
    setPatchError(null);
    setPatchNotice(null);
    try {
      await onApplyPatch(parsed.value as ArtifactPatch);
      setPatchNotice('Patch applied.');
    } catch (cause) {
      setPatchError(cause instanceof Error ? cause.message : String(cause ?? 'Patch failed.'));
    }
  };

  const dependencies = artifact.dependencies;
  const permissions = artifact.permissions;
  const references = artifact.references;

  return (
    <aside className="haru-artifact-inspector" aria-label="Artifact inspector">
      <section className="haru-artifact-inspector-section">
        <h3 className="haru-artifact-inspector-title">Inspector</h3>
        <dl className="haru-artifact-meta">
          <dt>Type</dt>
          <dd>{artifact.type}</dd>
          <dt>Renderer</dt>
          <dd>{artifact.renderer}</dd>
          <dt>Mode</dt>
          <dd>{artifactMode(artifact) === 'programmable' ? 'Programmable' : 'Instant'}</dd>
          <dt>Version</dt>
          <dd>v{artifact.version} · {artifact.versions_count} saved</dd>
          <dt>Source size</dt>
          <dd>{formatBytes(artifact.source.length)}</dd>
          <dt>Updated</dt>
          <dd>{formatRelativeTime(artifact.updated_at_ms)}</dd>
          <dt>Project</dt>
          <dd className="haru-artifact-break">{artifact.project_dir || '—'}</dd>
          {artifact.legacy_source && (
            <>
              <dt>Legacy source</dt>
              <dd className="haru-artifact-break">{artifact.legacy_source}</dd>
            </>
          )}
        </dl>
      </section>

      <section className="haru-artifact-inspector-section">
        <h3 className="haru-artifact-inspector-title">Dependencies &amp; links</h3>
        {dependencies.length === 0 ? (
          <p className="haru-artifact-muted">No linked artifacts.</p>
        ) : (
          <ul className="haru-artifact-chip-list">
            {dependencies.map((dependency) => (
              <li key={dependency}>{dependency}</li>
            ))}
          </ul>
        )}
      </section>

      <section className="haru-artifact-inspector-section">
        <h3 className="haru-artifact-inspector-title">Permissions</h3>
        {permissions.length === 0 ? (
          <p className="haru-artifact-muted">No permissions requested.</p>
        ) : (
          <ul className="haru-artifact-chip-list">
            {permissions.map((permission) => (
              <li key={permission}>{permission}</li>
            ))}
          </ul>
        )}
      </section>

      <section className="haru-artifact-inspector-section">
        <h3 className="haru-artifact-inspector-title">References</h3>
        <pre className="haru-artifact-code">{formatJson(references)}</pre>
      </section>

      <section className="haru-artifact-inspector-section">
        <h3 className="haru-artifact-inspector-title">State JSON</h3>
        <pre className="haru-artifact-code">{formatJson(artifact.state)}</pre>
      </section>

      {!readOnly && (
        <section className="haru-artifact-inspector-section">
          <h3 className="haru-artifact-inspector-title">Patch</h3>
          <textarea
            className="haru-artifact-textarea haru-artifact-textarea-short"
            aria-label="Patch JSON"
            value={patchText}
            spellCheck={false}
            onChange={(event) => {
              setPatchText(event.target.value);
              setPatchError(null);
              setPatchNotice(null);
            }}
          />
          {patchError && (
            <p className="haru-artifact-error" role="alert">
              {patchError}
            </p>
          )}
          {patchNotice && <p className="haru-artifact-muted">{patchNotice}</p>}
          <button
            type="button"
            className="haru-artifact-btn"
            onClick={() => void applyPatch()}
            disabled={saving}
          >
            {saving ? 'Applying…' : 'Apply patch'}
          </button>
        </section>
      )}
    </aside>
  );
}
