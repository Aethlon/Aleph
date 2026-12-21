import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowClockwiseIcon,
  CloudArrowUpIcon,
  CloudArrowDownIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { F } from '../../../packages/settings/shared';
import {
  cloudSyncPull,
  cloudSyncPush,
  cloudSyncStatus,
  type CloudSyncStatus,
} from '../../../lib/api/cloudSync';

function relTime(ms: number | null): string {
  if (!ms) return 'never';
  const seconds = Math.max(1, Math.round((Date.now() - ms) / 1000));
  if (seconds < 60) return `${seconds}s ago`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.round(hours / 24)}d ago`;
}

/**
 * Account cloud sync card. Pushes the core workspace snapshot (bots, default
 * workspace, shared memories, project threads) to the Aleph backend and pulls
 * remote changes back. Secrets stay local.
 */
export default function CloudSyncCard() {
  const [status, setStatus] = useState<CloudSyncStatus | null>(null);
  const [busy, setBusy] = useState<'push' | 'pull' | null>(null);
  const [notice, setNotice] = useState<{ text: string; tone: 'success' | 'error' } | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await cloudSyncStatus());
    } catch {
      setStatus(null);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const run = async (kind: 'push' | 'pull') => {
    if (busy) return;
    setBusy(kind);
    setNotice(null);
    try {
      const result = kind === 'push' ? await cloudSyncPush() : await cloudSyncPull();
      setStatus(result.status);
      setNotice({
        text:
          kind === 'push'
            ? `Pushed ${result.pushedEntities} workspace entities to Aleph cloud.`
            : `Pulled ${result.pulledEntities} remote entities from Aleph cloud.`,
        tone: 'success',
      });
    } catch (cause) {
      setNotice({
        text: cause instanceof Error ? cause.message : String(cause),
        tone: 'error',
      });
      void refresh();
    } finally {
      setBusy(null);
    }
  };

  const linked = Boolean(status?.linked);
  return (
    <section className="haru-cloud-sync-card" aria-labelledby="haru-cloud-sync-title">
      <div className="haru-cloud-sync-head">
        <div className="haru-cloud-sync-copy">
          <h4 id="haru-cloud-sync-title">Aleph cloud sync</h4>
          <p>
            Keeps bots, chats, the default workspace, shared memory and settings in sync across
            your linked devices. Provider keys, GitHub tokens and SSH keys stay local.
          </p>
        </div>
        <button
          type="button"
          className="haru-cloud-sync-refresh"
          aria-label="Refresh cloud sync status"
          title="Refresh cloud sync status"
          onClick={() => void refresh()}
        >
          <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </button>
      </div>

      <div className="haru-cloud-sync-meta">
        <span className="haru-cloud-sync-state" data-tone={linked ? 'online' : 'idle'}>
          <span className="haru-cloud-sync-dot" aria-hidden="true" />
          {linked ? 'Linked' : 'Not linked'}
        </span>
        {status?.deviceId && <span className="haru-cloud-sync-mono">device {status.deviceId.slice(0, 12)}</span>}
        {status?.lastSyncMs && (
          <span className="haru-cloud-sync-mono">last sync {relTime(status.lastSyncMs)}</span>
        )}
        {status?.pendingEntities ? (
          <span className="haru-cloud-sync-mono">{status.pendingEntities} pending</span>
        ) : null}
      </div>

      {notice && (
        <div className="haru-cloud-sync-notice" data-tone={notice.tone} role={notice.tone === 'error' ? 'alert' : 'status'}>
          {notice.tone === 'error' && (
            <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
          )}
          {notice.text}
        </div>
      )}

      <div className="haru-cloud-sync-actions">
        <button
          type="button"
          className="haru-cloud-sync-btn is-primary"
          onClick={() => void run('push')}
          disabled={!linked || busy !== null}
        >
          <PhosphorIcon icon={CloudArrowUpIcon} size={13} strokeWidth={1.7} color="currentColor" />
          {busy === 'push' ? 'Syncing…' : 'Sync now'}
        </button>
        <button
          type="button"
          className="haru-cloud-sync-btn"
          onClick={() => void run('pull')}
          disabled={!linked || busy !== null}
        >
          <PhosphorIcon icon={CloudArrowDownIcon} size={13} strokeWidth={1.7} color="currentColor" />
          {busy === 'pull' ? 'Pulling…' : 'Pull changes'}
        </button>
      </div>
      {!linked && (
        <p className="haru-cloud-sync-hint" style={{ fontFamily: F.sans }}>
          Link this device to your Aleph account above to enable cloud sync.
        </p>
      )}
    </section>
  );
}
