/**
 * Crew connection settings: the HARU server address and the bearer token.
 *
 * Shared by the Crew window and Settings > Crew. The token is write-only: the
 * field is empty on load, the stored token is never read back into the
 * webview (only `has_token` arrives), and saving without typing keeps it.
 */

import { useEffect, useState } from 'react';
import { CheckCircleIcon, PlugsConnectedIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { crewCheck } from './client';
import { useCrewSettings } from './useCrew';
import { toCrewError } from './types';

type Notice = { tone: 'info' | 'error' | 'ok'; message: string } | null;

export function CrewSettingsForm({
  compact = false,
  onChanged,
}: {
  compact?: boolean;
  /** Called after settings are saved or the token is cleared. */
  onChanged?: () => void | Promise<void>;
}) {
  const settings = useCrewSettings();
  const [baseUrl, setBaseUrl] = useState('');
  const [token, setToken] = useState('');
  const [notice, setNotice] = useState<Notice>(null);
  const [busy, setBusy] = useState<'save' | 'check' | 'clear' | null>(null);

  const savedBaseUrl = settings.info?.base_url;

  useEffect(() => {
    if (savedBaseUrl !== undefined) setBaseUrl(savedBaseUrl);
  }, [savedBaseUrl]);

  const save = async () => {
    setBusy('save');
    setNotice(null);
    try {
      const typed = token.trim();
      await settings.save(baseUrl.trim(), typed ? typed : undefined);
      setToken('');
      setNotice({ tone: 'ok', message: 'Server settings saved.' });
      await onChanged?.();
    } catch (cause) {
      setNotice({ tone: 'error', message: toCrewError(cause).message });
    } finally {
      setBusy(null);
    }
  };

  const check = async () => {
    setBusy('check');
    setNotice(null);
    try {
      const status = await crewCheck();
      setNotice({
        tone: 'ok',
        message: `Connected - ${status.agent_count} agent${status.agent_count === 1 ? '' : 's'} on the server.`,
      });
    } catch (cause) {
      setNotice({ tone: 'error', message: toCrewError(cause).message });
    } finally {
      setBusy(null);
    }
  };

  const clearToken = async () => {
    setBusy('clear');
    setNotice(null);
    try {
      await settings.clearToken();
      setToken('');
      setNotice({ tone: 'info', message: 'Saved token removed.' });
      await onChanged?.();
    } catch (cause) {
      setNotice({ tone: 'error', message: toCrewError(cause).message });
    } finally {
      setBusy(null);
    }
  };

  const hasToken = settings.info?.has_token ?? false;

  return (
    <div className={`crew-settings${compact ? ' crew-settings-compact' : ''}`}>
      <p className="crew-hint">
        Crew talks to a running Aleph server. The address is stored as configuration;
        the token is encrypted by the app and never leaves the Rust side.
      </p>

      <label className="crew-form-field" htmlFor="crew-settings-url">
        <span className="crew-form-label">Server address</span>
        <input
          id="crew-settings-url"
          className="crew-input"
          type="url"
          inputMode="url"
          placeholder="https://haru.example.com or http://127.0.0.1:8080"
          value={baseUrl}
          disabled={busy !== null || settings.loading}
          onChange={(event) => setBaseUrl(event.target.value)}
        />
        <span className="crew-form-hint">No trailing slash needed; http and https both work.</span>
      </label>

      <label className="crew-form-field" htmlFor="crew-settings-token">
        <span className="crew-form-label">
          Bearer token
          {hasToken ? <span className="crew-dim"> - saved</span> : null}
        </span>
        <input
          id="crew-settings-token"
          className="crew-input"
          type="password"
          autoComplete="off"
          spellCheck={false}
          placeholder={hasToken ? 'A token is saved - type to replace it' : 'Paste the server token'}
          value={token}
          disabled={busy !== null || settings.loading}
          onChange={(event) => setToken(event.target.value)}
        />
        <span className="crew-form-hint">
          Stored encrypted with the app key. It is never shown again, not even masked.
        </span>
      </label>

      {notice ? (
        <p
          className="crew-inline-error"
          data-tone={notice.tone}
          role={notice.tone === 'error' ? 'alert' : 'status'}
        >
          <PhosphorIcon
            icon={notice.tone === 'error' ? WarningCircleIcon : CheckCircleIcon}
            size={12}
            strokeWidth={1.7}
            color="currentColor"
          />
          {notice.message}
        </p>
      ) : null}
      {settings.error ? (
        <p className="crew-inline-error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={12} strokeWidth={1.7} color="currentColor" />
          {settings.error.message}
        </p>
      ) : null}

      <div className="crew-form-actions">
        {hasToken ? (
          <button type="button" className="crew-btn" disabled={busy !== null} onClick={() => void clearToken()}>
            {busy === 'clear' ? 'Removing…' : 'Remove token'}
          </button>
        ) : null}
        <button
          type="button"
          className="crew-btn"
          disabled={busy !== null || !settings.info?.configured}
          onClick={() => void check()}
        >
          <PhosphorIcon icon={PlugsConnectedIcon} size={12} strokeWidth={1.8} color="currentColor" />
          {busy === 'check' ? 'Testing…' : 'Test connection'}
        </button>
        <button
          type="button"
          className="crew-btn crew-btn-primary"
          disabled={busy !== null || !baseUrl.trim()}
          onClick={() => void save()}
        >
          {busy === 'save' ? 'Saving…' : 'Save'}
        </button>
      </div>
    </div>
  );
}
