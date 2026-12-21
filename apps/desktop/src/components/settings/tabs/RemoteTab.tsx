import { useCallback, useEffect, useState } from 'react';
import { motion } from 'framer-motion';
import { openUrl } from '@tauri-apps/plugin-opener';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowSquareOutIcon as ExternalLinkIcon,
  WarningCircleIcon as AlertCircleIcon,
  CopyIcon as Copy01Icon,
  GlobeIcon,
  LinkIcon as Link01Icon,
  TrashIcon as Delete02Icon,
} from '@phosphor-icons/react';
import { ALEPH_DASHBOARD_URL } from '../../../lib/api/aethlon';
import { Section, GhostInput, F, errorText as errText } from '../../../packages/settings/shared';
import AlephLinkCard from './BrowserLinkCard';
import CloudSyncCard from './CloudSyncCard';
import RemotePairingQr from './RemotePairingQr';
import {
  remotePairCreate,
  remotePairList,
  remotePairRevoke,
  remoteServerStart,
  remoteServerStatus,
  remoteServerStop,
  type RemoteClientInfo,
  type RemotePairing,
  type RemoteServerStatus,
} from '../../../lib/api/remote';
import { remoteConsoleUrl, remotePairingLink, remotePairingScope } from '../../../lib/remote/pairing';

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

function primaryButton(disabled = false): React.CSSProperties {
  return {
    display: 'inline-flex',
    alignItems: 'center',
    gap: 7,
    padding: '7px 14px',
    borderRadius: 7,
    border: 'none',
    background: 'var(--text-main)',
    color: 'var(--bg-base)',
    fontFamily: F.sans,
    fontSize: 'var(--font-xs)',
    fontWeight: 600,
    cursor: disabled ? 'default' : 'pointer',
    opacity: disabled ? 0.4 : 1,
    transition: 'opacity 0.15s ease',
  };
}

function ghostButton(disabled = false): React.CSSProperties {
  return {
    display: 'inline-flex',
    alignItems: 'center',
    gap: 6,
    padding: '7px 12px',
    borderRadius: 7,
    border: '1px solid var(--border)',
    background: 'var(--bg-card)',
    color: 'var(--text-main)',
    fontFamily: F.sans,
    fontSize: 'var(--font-xs)',
    cursor: disabled ? 'default' : 'pointer',
    opacity: disabled ? 0.4 : 1,
  };
}

export default function RemoteTab() {
  const [status, setStatus] = useState<RemoteServerStatus | null>(null);
  const [clients, setClients] = useState<RemoteClientInfo[]>([]);
  const [label, setLabel] = useState('');
  const [pairing, setPairing] = useState<RemotePairing | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showRevoked, setShowRevoked] = useState(false);

  const refresh = useCallback(async () => {
    try {
      const [next, paired] = await Promise.all([remoteServerStatus(), remotePairList()]);
      setStatus(next);
      setClients(paired);
      setError(null);
    } catch (e) {
      setError(errText(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const startLocalServer = async () => {
    setBusy('server-start');
    setError(null);
    try {
      await remoteServerStart(4318, false);
      await refresh();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const stopLocalServer = async () => {
    setBusy('server-stop');
    setError(null);
    try {
      await remoteServerStop();
      setPairing(null);
      await refresh();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const createPairing = async () => {
    if (!label.trim()) {
      setError('Name the device you are pairing');
      return;
    }
    setBusy('pair');
    setError(null);
    try {
      const created = await remotePairCreate(label.trim());
      setPairing(created);
      setLabel('');
      setCopied(false);
      setCopiedLink(false);
      await refresh();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const revoke = async (id: string) => {
    setBusy(id);
    setError(null);
    try {
      await remotePairRevoke(id);
      if (pairing?.client.id === id) setPairing(null);
      await refresh();
    } catch (e) {
      setError(errText(e));
    } finally {
      setBusy(null);
    }
  };

  const copyToken = async () => {
    if (!pairing) return;
    try {
      await navigator.clipboard.writeText(pairing.token);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setError('Clipboard is unavailable; select the token and copy it manually');
    }
  };

  const pairingLink = pairing ? remotePairingLink(status, pairing.token) : null;
  const pairingScope = remotePairingScope(status);

  const copyPairingLink = async () => {
    if (!pairingLink) return;
    try {
      await navigator.clipboard.writeText(pairingLink);
      setCopiedLink(true);
      window.setTimeout(() => setCopiedLink(false), 1600);
    } catch {
      setError('Clipboard is unavailable; select the link and copy it manually');
    }
  };

  const running = !!status?.running;
  const revokedCount = clients.filter((client) => client.revoked_at_ms).length;
  const visibleClients = showRevoked ? clients : clients.filter((client) => !client.revoked_at_ms);
  const dashboardUrl = `${ALEPH_DASHBOARD_URL.replace(/\/+$/, '')}/dashboard`;
  const remoteUrl = remoteConsoleUrl(status);

  const openExternal = async (url: string) => {
    try {
      await openUrl(url);
    } catch {
      window.open(url, '_blank', 'noopener,noreferrer');
    }
  };

  return (
    <div className="haru-remote-page">
      <header className="haru-remote-page__head">
        <div>
          <h3>Remote access</h3>
          <p>Link this device to your Aleph account to reach it from the dashboard, or manage local API tokens for the CLI.</p>
        </div>
        <div className="haru-remote-page__links">
          <button type="button" style={ghostButton()} onClick={() => void openExternal(dashboardUrl)}>
            <PhosphorIcon icon={ExternalLinkIcon} size={12} strokeWidth={1.7} color="currentColor" />
            Aleph dashboard
          </button>
          <button
            type="button"
            style={ghostButton(!remoteUrl)}
            disabled={!remoteUrl}
            title={remoteUrl ?? 'Start local access to open the remote view'}
            onClick={() => remoteUrl && void openExternal(remoteUrl)}
          >
            <PhosphorIcon icon={GlobeIcon} size={12} strokeWidth={1.7} color="currentColor" />
            Remote view
          </button>
        </div>
      </header>
      {error && (
        <div
          role="alert"
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 8,
            margin: '10px 0',
            padding: '9px 11px',
            borderRadius: 'var(--radius-input)',
            border: '1px solid color-mix(in srgb, var(--error) 35%, transparent)',
            color: 'var(--error)',
            fontSize: 'var(--font-xs)',
            fontFamily: F.sans,
          }}
        >
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
          {error}
        </div>
      )}

      <div className="haru-remote-stack">
        <AlephLinkCard onChange={() => void refresh()} />
        <CloudSyncCard />

        <details className="haru-remote-advanced">
          <summary>Advanced · Local API tokens for CLI &amp; scripts</summary>
          <div className="haru-remote-advanced__body">
            <p className="haru-remote-advanced__hint">
              Local-only pairing tokens for the <code>haru</code> CLI and scripts. They do not use your Aleph
              account or the dashboard and are separate from Aleph device linking.
            </p>

            <div className="haru-remote-local-server">
              <span className="haru-remote-local-server__status">
                <span className="haru-servers-dot" data-tone={running ? 'online' : 'idle'} aria-hidden="true" />
                {running
                  ? `Local API server running on ${status?.listen_addr || '127.0.0.1:4318'}`
                  : 'Local API server is off'}
              </span>
              {running ? (
                <button
                  type="button"
                  style={ghostButton(busy === 'server-stop')}
                  disabled={busy !== null}
                  onClick={() => void stopLocalServer()}
                >
                  {busy === 'server-stop' ? 'Stopping…' : 'Stop access'}
                </button>
              ) : (
                <button
                  type="button"
                  style={ghostButton(busy === 'server-start')}
                  disabled={busy !== null}
                  onClick={() => void startLocalServer()}
                >
                  {busy === 'server-start' ? 'Starting…' : 'Start local access'}
                </button>
              )}
            </div>

            <Section title={`Local API tokens (${clients.length - revokedCount})`}>
              <p className="haru-remote-devices__intro">
                {running
                  ? 'Create a named token to show a local-only link and QR for a device that can reach this machine.'
                  : 'Start local access to create a local-only token for the CLI or scripts.'}
              </p>
              <div style={{ display: 'flex', gap: 12, alignItems: 'flex-end', flexWrap: 'wrap' }}>
                <div style={{ flex: 1, minWidth: 220 }}>
                  <GhostInput label="Device name" value={label} onChange={setLabel} placeholder="Phone, laptop, CI…" />
                </div>
                <button
                  type="button"
                  style={primaryButton(busy === 'pair' || !running)}
                  disabled={busy !== null || !running || !label.trim()}
                  onClick={() => void createPairing()}
                  title={running ? 'Create a local pairing token' : 'Start local access first'}
                >
                  {busy === 'pair' ? 'Creating…' : 'Create token'}
                </button>
              </div>

              {pairing && (
                <motion.div
                  initial={{ opacity: 0, y: 4 }}
                  animate={{ opacity: 1, y: 0 }}
                  transition={{ duration: 0.18 }}
                  className="haru-remote-pairing"
                >
                  <div className="haru-remote-pairing__body">
                    <div className="haru-remote-pairing__head">
                      <span className="haru-remote-pairing__title">Local token for {pairing.client.label}</span>
                      <span className="haru-remote-pairing__actions">
                        <button type="button" style={ghostButton()} onClick={() => void copyToken()}>
                          <PhosphorIcon icon={Copy01Icon} size={12} strokeWidth={1.7} color="currentColor" />
                          {copied ? 'Copied' : 'Copy token'}
                        </button>
                        {pairingLink && (
                          <button type="button" style={ghostButton()} onClick={() => void copyPairingLink()}>
                            <PhosphorIcon icon={Link01Icon} size={12} strokeWidth={1.7} color="currentColor" />
                            {copiedLink ? 'Copied' : 'Copy link'}
                          </button>
                        )}
                        <button
                          type="button"
                          style={ghostButton(busy === pairing.client.id)}
                          disabled={busy !== null}
                          onClick={() => void revoke(pairing.client.id)}
                          title="Revoke this token"
                        >
                          <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.7} color="currentColor" />
                          Revoke
                        </button>
                      </span>
                    </div>
                    <div className="haru-remote-pairing__token">{pairing.token}</div>
                    <p className="haru-remote-pairing__note">
                      Shown once. Local-only: paste the token into the console&apos;s “Pair this device” screen,
                      or open the link and scan the QR. The token and link stay valid until you revoke this
                      device.
                    </p>
                  </div>
                  <RemotePairingQr
                    link={pairingLink}
                    scope={pairingScope}
                    emptyLabel="Link unavailable"
                    emptyHint="The server must be running and expose a console URL to build a browser link for this token."
                  />
                </motion.div>
              )}

              <div style={{ marginTop: 14, display: 'flex', flexDirection: 'column', gap: 8 }}>
                {visibleClients.length === 0 && (
                  <div style={{ padding: '12px 2px', fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
                    No local API tokens yet.
                  </div>
                )}
                {visibleClients.map((client) => {
                  const revoked = !!client.revoked_at_ms;
                  return (
                    <div
                      key={client.id}
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 10,
                        padding: '10px 12px',
                        borderRadius: 'var(--radius-input)',
                        border: '1px solid var(--border)',
                        background: 'var(--bg-surface)',
                        opacity: revoked ? 0.55 : 1,
                      }}
                    >
                      <div className="haru-remote-devices__item">
                        <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: '2px 8px' }}>
                          <span style={{ fontFamily: F.sans, fontSize: 'var(--font-sm)', color: 'var(--text-main)' }}>
                            {client.label}
                          </span>
                          <span style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
                            …{client.token_hint}
                          </span>
                          {revoked && (
                            <span style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--error)' }}>
                              revoked
                            </span>
                          )}
                        </div>
                        <div style={{ marginTop: 2, fontFamily: F.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
                          Last used {relTime(client.last_seen_at_ms)}
                        </div>
                      </div>
                      {!revoked && (
                        <button
                          type="button"
                          style={ghostButton(busy === client.id)}
                          disabled={busy !== null}
                          onClick={() => void revoke(client.id)}
                          title="Revoke this token"
                        >
                          <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.7} color="currentColor" />
                          Revoke
                        </button>
                      )}
                    </div>
                  );
                })}
                {revokedCount > 0 && (
                  <button
                    type="button"
                    style={{ ...ghostButton(), alignSelf: 'flex-start', marginTop: 2 }}
                    onClick={() => setShowRevoked((current) => !current)}
                  >
                    {showRevoked ? 'Hide revoked' : `Show ${revokedCount} revoked`}
                  </button>
                )}
              </div>
            </Section>
          </div>
        </details>
      </div>
    </div>
  );
}
