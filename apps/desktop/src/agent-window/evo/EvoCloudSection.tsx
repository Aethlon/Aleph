import { useCallback, useEffect, useMemo, useState } from 'react';
import type { EvoEpisode, EvoStrategy } from './api';
import {
  buildEvoCloudBatch,
  buildFeedbackForCloudStrategy,
  deleteEvoCloudTelemetry,
  readCloudStrategies,
  readEvoCloudPrefs,
  refreshEvoCloudVersion,
  setEvoCloudConsent,
  submitEvoCloudFeedback,
  syncEvoCloud,
  type EvoCloudPrefs,
  type EvoCloudStrategy,
} from './evoCloud';
import './evo-panel.css';

function formatWhen(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return 'never';
  try {
    return new Date(ms).toLocaleString();
  } catch {
    return '—';
  }
}

function statusLabel(status: string): string {
  return status.replace(/_/g, ' ');
}

/**
 * EVO Cloud intelligence + Privacy & telemetry sections.
 *
 * Up: opt-in sanitized episode telemetry (queued offline, exponential backoff).
 * Down: signed strategy registry + feedback + telemetry deletion.
 */
export function EvoCloudSection({
  episodes,
  strategies,
}: {
  episodes: EvoEpisode[];
  strategies: EvoStrategy[];
}) {
  const [prefs, setPrefs] = useState<EvoCloudPrefs>(() => readEvoCloudPrefs());
  const [cloudStrategies, setCloudStrategies] = useState<EvoCloudStrategy[]>(() =>
    readCloudStrategies(),
  );
  const [syncing, setSyncing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showPreview, setShowPreview] = useState(false);

  useEffect(() => {
    void refreshEvoCloudVersion().then((next) => setPrefs(next));
  }, []);

  const runSync = useCallback(
    async (force = false) => {
      if (syncing) return;
      setSyncing(true);
      setError(null);
      setMessage(null);
      try {
        const result = await syncEvoCloud(episodes, strategies, { force });
        setPrefs(readEvoCloudPrefs());
        setCloudStrategies(result.cloudStrategies);
        if (result.error) {
          setError(result.error);
        } else {
          const parts = [];
          if (result.uploaded > 0) parts.push(`${result.uploaded} episode${result.uploaded === 1 ? '' : 's'} uploaded`);
          if (result.duplicates > 0) parts.push(`${result.duplicates} duplicate${result.duplicates === 1 ? '' : 's'} skipped`);
          if (result.queued > 0) parts.push(`${result.queued} queued offline`);
          if (result.manifest) parts.push(`registry v${result.manifest.version}`);
          setMessage(parts.join(' · ') || 'Cloud is up to date.');
        }
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause));
      } finally {
        setSyncing(false);
      }
    },
    [episodes, strategies, syncing],
  );

  // Auto-sync when consent is on, throttled to once a minute per panel session.
  useEffect(() => {
    if (!prefs.cloudTelemetry) return;
    if (Date.now() - prefs.lastSyncAtMs < 60_000) return;
    void runSync(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [prefs.cloudTelemetry, prefs.lastSyncAtMs]);

  const preview = useMemo(() => {
    const queued = prefs.queue.length > 0 ? prefs.queue[prefs.queue.length - 1].payload : null;
    if (queued) return queued;
    return buildEvoCloudBatch(episodes, strategies, prefs);
  }, [episodes, strategies, prefs]);

  const toggleCloud = (checked: boolean) => {
    const next = setEvoCloudConsent({ cloudTelemetry: checked });
    setPrefs(next);
    setError(null);
    setMessage(
      checked
        ? 'Cloud telemetry enabled. Only sanitized execution metrics are uploaded.'
        : 'Cloud telemetry disabled. Pending uploads were discarded.',
    );
    if (checked) void runSync(true);
  };

  const toggleDiagnostics = (checked: boolean) => {
    const next = setEvoCloudConsent({ diagnostics: checked });
    setPrefs(next);
    setMessage(
      checked
        ? 'Diagnostic content consent enabled.'
        : 'Diagnostic content consent disabled.',
    );
  };

  const sendFeedback = async (strategy: EvoCloudStrategy) => {
    setBusyKey(strategy.strategyKey);
    setError(null);
    setMessage(null);
    try {
      const item = buildFeedbackForCloudStrategy(strategy, episodes, strategies);
      if (!item) {
        setMessage('No local episodes to derive feedback from yet.');
        return;
      }
      const result = await submitEvoCloudFeedback([item]);
      if (result.rolledBack.includes(strategy.strategyKey)) {
        setMessage(`${strategy.name} regressed and was rolled back by Aleph Cloud.`);
      } else {
        setMessage(`Feedback sent for ${strategy.name} (${item.metrics.verified_rate} verified rate).`);
      }
      setCloudStrategies(readCloudStrategies());
      setPrefs(readEvoCloudPrefs());
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusyKey(null);
    }
  };

  const removeTelemetry = async () => {
    if (deleting) return;
    const ok = typeof window !== 'undefined' && typeof window.confirm === 'function'
      ? window.confirm(
          'Delete all EVO cloud telemetry associated with your account? Local learning data stays on this device.',
        )
      : true;
    if (!ok) return;
    setDeleting(true);
    setError(null);
    setMessage(null);
    try {
      const result = await deleteEvoCloudTelemetry();
      setPrefs(readEvoCloudPrefs());
      setCloudStrategies(readCloudStrategies());
      setMessage(`Deleted ${result.deleted} cloud telemetry record${result.deleted === 1 ? '' : 's'}.`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDeleting(false);
    }
  };

  const previewJson = preview
    ? JSON.stringify(preview, null, 2).slice(0, 6000)
    : 'Nothing new to upload — every local episode is already synced.';

  return (
    <>
      <section className="haw-evo-section" aria-label="Cloud intelligence">
        <div className="haw-evo-section-head">
          <h3>Cloud intelligence</h3>
          <span className="haw-evo-count">{cloudStrategies.length}</span>
        </div>
        <p className="haw-evo-quiet">
          Strategies published by Aleph Cloud from consented fleet outcomes. Each payload is
          HMAC-signed; feedback drives trials, score and automatic rollback.
        </p>
        {cloudStrategies.length === 0 ? (
          <p className="haw-evo-quiet">
            {prefs.cloudTelemetry
              ? 'No cloud strategies downloaded yet. Press Sync now.'
              : 'Enable cloud telemetry below to receive validated strategies.'}
          </p>
        ) : (
          <ul className="haw-evo-cloud-list">
            {cloudStrategies.map((strategy) => (
              <li key={strategy.strategyKey} className="haw-evo-cloud-strategy">
                <div className="haw-evo-cloud-strategy-head">
                  <strong>{strategy.name}</strong>
                  <span className="haw-evo-chip" data-status={strategy.status}>
                    {statusLabel(strategy.status)}
                  </span>
                  <span className="haw-evo-version">
                    v{strategy.version} · gen {strategy.generation}
                  </span>
                </div>
                {strategy.description ? (
                  <p className="haw-evo-cloud-desc">{strategy.description}</p>
                ) : null}
                {strategy.changeNote ? (
                  <p className="haw-evo-cloud-note">{strategy.changeNote}</p>
                ) : null}
                <div className="haw-evo-cloud-meta">
                  <span>score {strategy.score.toFixed(2)}</span>
                  <span>
                    trials {strategy.trials} · wins {strategy.wins}
                  </span>
                  {strategy.minHaruVersion ? <span>needs ≥ {strategy.minHaruVersion}</span> : null}
                  <button
                    type="button"
                    className="haw-mini-btn"
                    disabled={busyKey === strategy.strategyKey || !prefs.cloudTelemetry}
                    title={
                      prefs.cloudTelemetry
                        ? 'Report how this strategy performed on this device'
                        : 'Enable cloud telemetry to send feedback'
                    }
                    onClick={() => void sendFeedback(strategy)}
                  >
                    {busyKey === strategy.strategyKey ? 'Sending…' : 'Send feedback'}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="haw-evo-section" aria-label="Privacy and telemetry">
        <div className="haw-evo-section-head">
          <h3>Privacy &amp; telemetry</h3>
          <span className="haw-evo-count">{prefs.queue.length} queued</span>
        </div>
        <p className="haw-evo-quiet">
          Local learning always works. Cloud telemetry is opt-in and uploads only sanitized
          execution metrics: task type, duration, tool calls, verification, outcome, strategy
          version, app version, OS/arch and hardware bucket. Source code, prompts, file paths,
          terminal output, credentials and raw memory are never uploaded.
        </p>
        <label className="haw-evo-toggle">
          <input
            type="checkbox"
            checked={prefs.cloudTelemetry}
            onChange={(event) => toggleCloud(event.target.checked)}
          />
          <span>
            <strong>Cloud telemetry</strong>
            <em>Share sanitized execution outcomes with Aleph Cloud (off by default).</em>
          </span>
        </label>
        <label className="haw-evo-toggle">
          <input
            type="checkbox"
            checked={prefs.diagnostics}
            disabled={!prefs.cloudTelemetry}
            onChange={(event) => toggleDiagnostics(event.target.checked)}
          />
          <span>
            <strong>Optional diagnostic content</strong>
            <em>Separate consent for richer diagnostic metadata. Off by default.</em>
          </span>
        </label>
        <dl className="haw-evo-cloud-facts">
          <div>
            <dt>Installation</dt>
            <dd>{prefs.installationId.slice(0, 18)}…</dd>
          </div>
          <div>
            <dt>HARU version</dt>
            <dd>{prefs.haruVersion}</dd>
          </div>
          <div>
            <dt>Last sync</dt>
            <dd>{formatWhen(prefs.lastSyncAtMs)}</dd>
          </div>
          <div>
            <dt>Registry</dt>
            <dd>v{prefs.lastManifestVersion || 0}</dd>
          </div>
        </dl>
        <div className="haw-evo-cloud-actions">
          <button
            type="button"
            className="haw-mini-btn"
            disabled={syncing || !prefs.cloudTelemetry}
            title={prefs.cloudTelemetry ? 'Upload queued telemetry and fetch strategies' : 'Enable cloud telemetry first'}
            onClick={() => void runSync(true)}
          >
            {syncing ? 'Syncing…' : 'Sync now'}
          </button>
          <button
            type="button"
            className="haw-mini-btn"
            onClick={() => setShowPreview((value) => !value)}
          >
            {showPreview ? 'Hide upload preview' : 'Preview upload'}
          </button>
          <button
            type="button"
            className="haw-mini-btn haw-evo-danger"
            disabled={deleting}
            onClick={() => void removeTelemetry()}
          >
            {deleting ? 'Deleting…' : 'Delete cloud telemetry'}
          </button>
        </div>
        {message ? <p className="haw-evo-cloud-status" role="status">{message}</p> : null}
        {error ? <p className="haw-evo-cloud-status is-error" role="alert">{error}</p> : null}
        {showPreview ? (
          <pre className="haw-evo-cloud-preview" aria-label="Upload preview">
            {previewJson}
          </pre>
        ) : null}
      </section>
    </>
  );
}
