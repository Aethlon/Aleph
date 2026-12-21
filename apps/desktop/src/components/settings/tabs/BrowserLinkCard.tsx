import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowSquareOutIcon as ExternalLinkIcon,
  CheckCircleIcon as CheckCircle01Icon,
  CopyIcon as Copy01Icon,
  LinkIcon as Link01Icon,
  TrashIcon as Delete02Icon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import {
  aethlonLinkBegin,
  aethlonLinkCancel,
  aethlonLinkPoll,
  aethlonLinkStatus,
  aethlonUnlink,
  alephDashboardDevicesUrl,
  type AethlonLinkStatus,
  type AethlonPendingLink,
} from '../../../lib/api/aethlon';
import { errorText, GhostInput } from '../../../packages/settings/shared';
import { Modal } from '../../ui/Modal';
import { LinkQr } from './RemotePairingQr';
import './servers-tab.css';

const POLL_INTERVAL_MS = 2000;
const LINK_TTL_MS = 10 * 60 * 1000;

function defaultDeviceName(): string {
  try {
    const host = window.location.hostname;
    if (
      host &&
      !['localhost', '127.0.0.1', '::1', 'tauri.localhost'].includes(host.toLowerCase()) &&
      !/^\d/.test(host)
    ) {
      return host;
    }
  } catch {
    /* ignore */
  }
  const ua = typeof navigator !== 'undefined' ? navigator.userAgent || '' : '';
  if (/Windows/i.test(ua)) return 'Windows Desktop';
  if (/Mac/i.test(ua)) return 'Mac Desktop';
  if (/Linux/i.test(ua)) return 'Linux Desktop';
  return 'My Desktop';
}

function parseExpiry(value: string): number | null {
  if (!value) return null;
  const numeric = Number(value);
  if (Number.isFinite(numeric) && numeric > 0) return numeric < 1e12 ? numeric * 1000 : numeric;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

function samePending(a: AethlonPendingLink, b: AethlonPendingLink): boolean {
  return a.code === b.code && a.expires_at === b.expires_at && a.link_url === b.link_url;
}

function isTerminalLinkError(message: string): boolean {
  return /denied|deny|expired|expire|invalid|already\s+(?:linked|used|claimed)|revoked|cancell?ed/i.test(
    message,
  );
}

function shortRelayId(id: string): string {
  if (id.length <= 14) return id;
  return `${id.slice(0, 8)}…${id.slice(-4)}`;
}

function connectionMeta(connection: string): { label: string; tone: 'online' | 'warn' | 'error' } {
  switch (connection.toLowerCase()) {
    case 'connected':
      return { label: 'Connected', tone: 'online' };
    case 'connecting':
      return { label: 'Connecting…', tone: 'warn' };
    case 'reconnecting':
      return { label: 'Reconnecting…', tone: 'warn' };
    default:
      return { label: 'Disconnected', tone: 'error' };
  }
}

/**
 * Aleph account linking: desktop-initiated code + locally rendered QR for the
 * dashboard link. The QR encodes only the short-lived dashboard `link_url`.
 * Local pairing tokens for the CLI/scripts live under Advanced in RemoteTab.
 */
export default function AlephLinkCard({ onChange }: { onChange?: () => void }) {
  const [status, setStatus] = useState<AethlonLinkStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [deviceName, setDeviceName] = useState(defaultDeviceName);
  const [pending, setPending] = useState<AethlonPendingLink | null>(null);
  const [pendingStartedAt, setPendingStartedAt] = useState(0);
  const [dashboardLinkUrl, setDashboardLinkUrl] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [copiedCode, setCopiedCode] = useState(false);
  const [confirmUnlink, setConfirmUnlink] = useState(false);
  const onChangeRef = useRef(onChange);

  useEffect(() => {
    onChangeRef.current = onChange;
  }, [onChange]);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const next = await aethlonLinkStatus();
        if (cancelled) return;
        setStatus(next);
        if (next.device_name) setDeviceName(next.device_name);
        if (next.pending && !next.linked) {
          setPending(next.pending);
          setPendingStartedAt(Date.now());
          setNow(Date.now());
          if (next.pending.link_url) setDashboardLinkUrl(next.pending.link_url);
        }
        if (next.last_error) setError(next.last_error);
      } catch (cause) {
        if (!cancelled) setError(errorText(cause));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!copiedCode) return;
    const timer = window.setTimeout(() => setCopiedCode(false), 1600);
    return () => window.clearTimeout(timer);
  }, [copiedCode]);

  const expiresAtMs = useMemo(() => {
    if (!pending) return null;
    const parsed = parseExpiry(pending.expires_at);
    if (parsed) return parsed;
    return pendingStartedAt ? pendingStartedAt + LINK_TTL_MS : null;
  }, [pending, pendingStartedAt]);

  useEffect(() => {
    if (!pending) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [pending]);

  useEffect(() => {
    if (!pending || !expiresAtMs) return;
    if (now < expiresAtMs) return;
    setPending(null);
    setError('The linking code expired. Create a new code to try again.');
  }, [pending, expiresAtMs, now]);

  useEffect(() => {
    if (!pending) return;
    let cancelled = false;
    let timer: number | null = null;

    const tick = async () => {
      if (cancelled) return;
      setNow(Date.now());
      if (expiresAtMs && Date.now() >= expiresAtMs) {
        setPending(null);
        setError('The linking code expired. Create a new code to try again.');
        return;
      }
      try {
        const next = await aethlonLinkPoll();
        if (cancelled) return;
        setStatus(next);
        if (next.linked) {
          setPending(null);
          setError(null);
          if (next.device_name) setDeviceName(next.device_name);
          onChangeRef.current?.();
          return;
        }
        if (next.pending) {
          setPending((current) =>
            current && samePending(current, next.pending!) ? current : next.pending,
          );
          setError(next.last_error || null);
        } else if (next.last_error) {
          setPending(null);
          setError(next.last_error);
          return;
        }
      } catch (cause) {
        if (cancelled) return;
        const message = errorText(cause);
        if (isTerminalLinkError(message)) {
          setPending(null);
          setError(message);
          return;
        }
        setError(message);
      }
      if (!cancelled) {
        timer = window.setTimeout(() => {
          void tick();
        }, POLL_INTERVAL_MS);
      }
    };

    timer = window.setTimeout(() => {
      void tick();
    }, POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      if (timer != null) window.clearTimeout(timer);
    };
  }, [pending, expiresAtMs]);

  const refreshStatus = useCallback(async () => {
    try {
      const next = await aethlonLinkStatus();
      setStatus(next);
      if (next.device_name) setDeviceName(next.device_name);
      if (next.last_error) setError(next.last_error);
    } catch (cause) {
      setError(errorText(cause));
    }
  }, []);

  const beginLink = async () => {
    const name = deviceName.trim();
    if (!name) {
      setError('Give this device a name first.');
      return;
    }
    setBusy('begin');
    setError(null);
    setNotice(null);
    try {
      const created = await aethlonLinkBegin(name);
      if (!created.link_url) {
        throw new Error('The linking response did not include a dashboard link.');
      }
      setPending(created);
      setPendingStartedAt(Date.now());
      setNow(Date.now());
      setDashboardLinkUrl(created.link_url);
      setCopiedCode(false);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const cancelLink = async () => {
    setBusy('cancel');
    setError(null);
    setNotice(null);
    try {
      await aethlonLinkCancel();
      setPending(null);
      setNotice('Linking cancelled. No code or QR is active.');
    } catch (cause) {
      setPending(null);
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const openDashboard = async (url: string | null | undefined, fallbackMessage?: string) => {
    if (!url) {
      if (fallbackMessage) setError(fallbackMessage);
      return;
    }
    setBusy('open');
    setError(null);
    setNotice(null);
    try {
      await openUrl(url);
    } catch {
      try {
        await navigator.clipboard.writeText(url);
        setNotice('Could not open a browser. The link was copied to your clipboard.');
      } catch {
        setError(`Could not open the dashboard. Copy this link manually: ${url}`);
      }
    } finally {
      setBusy(null);
    }
  };

  const copyCode = async () => {
    if (!pending) return;
    try {
      await navigator.clipboard.writeText(pending.code);
      setCopiedCode(true);
    } catch {
      setError('Clipboard is unavailable; select the code and copy it manually');
    }
  };

  const unlink = async () => {
    setBusy('unlink');
    setError(null);
    setNotice(null);
    try {
      await aethlonUnlink();
      setConfirmUnlink(false);
      setPending(null);
      setStatus((current) =>
        current
          ? {
              ...current,
              linked: false,
              pending: null,
              connection: 'disconnected',
              service_registered: false,
              last_error: null,
            }
          : current,
      );
      setNotice('This device was unlinked from Aleph.');
      await refreshStatus();
      onChangeRef.current?.();
    } catch (cause) {
      setConfirmUnlink(false);
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const linked = !!status?.linked;
  const devicesUrl = alephDashboardDevicesUrl(dashboardLinkUrl);
  const connection = connectionMeta(status?.connection ?? 'disconnected');
  const remainingMs = expiresAtMs ? Math.max(0, expiresAtMs - now) : 0;
  const displayName = status?.device_name || deviceName || 'This device';

  return (
    <section
      className="haru-aleph-link"
      aria-labelledby="haru-aleph-link-title"
      data-state={linked ? 'linked' : pending ? 'pending' : 'unlinked'}
    >
      {!linked && (
        <div className="haru-aleph-link__head">
          <div className="haru-aleph-link__heading">
            <div className="haru-aleph-link__state">
              <span
                className="haru-servers-dot"
                data-tone={pending ? 'warn' : 'idle'}
                aria-hidden="true"
              />
              {pending ? 'Aleph account · waiting' : 'Aleph account'}
            </div>
            <h4 id="haru-aleph-link-title">Link this device to Aleph</h4>
            <p>
              Create a linking code, then approve it in the Aleph dashboard. The dashboard opens automatically
              with the code filled in.
            </p>
          </div>
        </div>
      )}

      {loading && (
        <div className="haru-aleph-link__loading" role="status">
          <span className="haru-aleph-spinner" aria-hidden="true" />
          Checking this device…
        </div>
      )}

      {error && (
        <div className="haru-aleph-alert" role="alert">
          <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.8} color="currentColor" />
          <span>{error}</span>
        </div>
      )}
      {notice && (
        <div className="haru-aleph-notice" role="status">
          <PhosphorIcon icon={CheckCircle01Icon} size={13} strokeWidth={1.8} color="currentColor" />
          <span>{notice}</span>
        </div>
      )}

      {!loading && linked && (
        <div className="haru-aleph-account-line">
          <div className="haru-aleph-account-line__main">
            <span
              className="haru-servers-dot"
              data-tone={connection.tone}
              aria-hidden="true"
            />
            <h4 id="haru-aleph-link-title" className="haru-aleph-account-line__name">
              {displayName}
            </h4>
            <span className="haru-aleph-account-line__sep" aria-hidden="true">·</span>
            <span
              className="haru-aleph-account-line__detail haru-aleph-account-line__detail--mono"
              title={status?.relay_device_id ?? undefined}
            >
              {status?.relay_device_id ? shortRelayId(status.relay_device_id) : '—'}
            </span>
            <span className="haru-aleph-account-line__sep" aria-hidden="true">·</span>
            <span className="haru-aleph-account-line__detail" data-tone={connection.tone}>
              {connection.label}
            </span>
            <span className="haru-aleph-account-line__sep" aria-hidden="true">·</span>
            <span
              className="haru-aleph-account-line__detail"
              data-tone={status?.service_registered ? 'online' : 'warn'}
            >
              {status?.service_registered ? 'Registered' : 'Not registered'}
            </span>
            <span className="haru-aleph-account-line__sep" aria-hidden="true">·</span>
            <span
              className="haru-aleph-account-line__detail"
              data-tone={status?.daemon_running ? 'online' : 'error'}
            >
              {status?.daemon_running ? 'Running on 127.0.0.1:4318' : 'Not running'}
            </span>
          </div>
          <div className="haru-aleph-account-line__actions">
            <button
              type="button"
              className="haru-aleph-inline-btn"
              disabled={busy !== null}
              onClick={() => void openDashboard(devicesUrl)}
            >
              <PhosphorIcon icon={ExternalLinkIcon} size={12} strokeWidth={1.8} color="currentColor" />
              Manage in dashboard
            </button>
            <button
              type="button"
              className="haru-aleph-inline-btn haru-aleph-btn--danger"
              disabled={busy !== null}
              onClick={() => setConfirmUnlink(true)}
            >
              <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.8} color="currentColor" />
              Unlink this device
            </button>
          </div>
        </div>
      )}

      {!loading && !linked && pending && (
        <div className="haru-aleph-pending">
          <div className="haru-aleph-pending__body">
            <div>
              <span className="haru-aleph-meta__label">Linking code</span>
              <div className="haru-aleph-code-row">
                <span className="haru-aleph-code" data-testid="aleph-link-code">
                  {pending.code}
                </span>
                <button type="button" className="haru-servers-btn" onClick={() => void copyCode()}>
                  <PhosphorIcon icon={Copy01Icon} size={13} strokeWidth={1.8} color="currentColor" />
                  {copiedCode ? 'Copied' : 'Copy code'}
                </button>
              </div>
            </div>
            <span className="haru-aleph-expiry">
              {remainingMs > 0
                ? `Expires in ${formatCountdown(remainingMs)}`
                : 'Linking code expired'}
            </span>
            <span className="haru-aleph-waiting" role="status" aria-live="polite">
              <span className="haru-aleph-waiting__dot" aria-hidden="true" />
              Waiting for approval…
            </span>
            <div className="haru-aleph-actions">
              <button
                type="button"
                className="haru-servers-btn haru-servers-btn--accent"
                disabled={busy !== null}
                onClick={() => void openDashboard(pending.link_url)}
              >
                <PhosphorIcon icon={ExternalLinkIcon} size={13} strokeWidth={1.8} color="currentColor" />
                Open dashboard to approve
              </button>
              <button
                type="button"
                className="haru-servers-btn"
                disabled={busy !== null}
                onClick={() => void cancelLink()}
              >
                {busy === 'cancel' ? 'Cancelling…' : 'Cancel'}
              </button>
            </div>
          </div>
          <LinkQr link={pending.link_url} />
        </div>
      )}

      {!loading && !linked && !pending && (
        <>
          <div className="haru-aleph-form">
            <div className="haru-aleph-form__field">
              <GhostInput
                label="Device name"
                value={deviceName}
                onChange={setDeviceName}
                placeholder="My Desktop"
              />
            </div>
            <button
              type="button"
              className="haru-servers-btn haru-servers-btn--accent"
              disabled={busy !== null || !deviceName.trim()}
              onClick={() => void beginLink()}
            >
              <PhosphorIcon icon={Link01Icon} size={13} strokeWidth={1.8} color="currentColor" />
              {busy === 'begin' ? 'Creating code…' : 'Create linking code'}
            </button>
          </div>
          <div className="haru-aleph-actions">
            <button
              type="button"
              className="haru-servers-btn"
              disabled={busy !== null}
              onClick={() => void openDashboard(devicesUrl)}
            >
              <PhosphorIcon icon={ExternalLinkIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Manage devices in dashboard
            </button>
          </div>
        </>
      )}

      <Modal
        open={confirmUnlink}
        onClose={() => {
          if (busy !== 'unlink') setConfirmUnlink(false);
        }}
        title="Unlink this device?"
        size="sm"
      >
        <div className="haru-aleph-confirm">
          <p>
            This stops the Aethlon connection and removes the stored Aleph credentials from this computer.
            The device will show as offline in the dashboard. Local API tokens for the CLI and scripts are
            not affected.
          </p>
          <div className="haru-aleph-confirm__actions">
            <button
              type="button"
              className="haru-servers-btn"
              disabled={busy === 'unlink'}
              onClick={() => setConfirmUnlink(false)}
            >
              Cancel
            </button>
            <button
              type="button"
              className="haru-servers-btn haru-aleph-btn--danger"
              disabled={busy === 'unlink'}
              onClick={() => void unlink()}
            >
              <PhosphorIcon icon={Delete02Icon} size={13} strokeWidth={1.8} color="currentColor" />
              {busy === 'unlink' ? 'Unlinking…' : 'Unlink this device'}
            </button>
          </div>
        </div>
      </Modal>
    </section>
  );
}
