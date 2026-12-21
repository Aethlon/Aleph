import { useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  KeyIcon as Key01Icon,
  LockKeyIcon as LockPasswordIcon,
  ShieldCheckIcon as ShieldCheck01Icon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import {
  remoteServerStoreCredential,
  remoteServerTrust,
  type RemoteAuthKind,
} from '../../lib/api/remoteServers';

export interface RemoteCredentialRequest {
  session_id?: string | null;
  server_id: string;
  server_name: string;
  host: string;
  port: number;
  username: string;
  auth_kind: RemoteAuthKind;
  kind: 'credential' | 'host_key';
  fingerprint?: string | null;
}

/**
 * The secure credential card for remote runs. It replaces the composer while
 * it is open, exactly like the questionnaire. Values go straight to the
 * encrypted vault; the card never renders a stored credential and the agent
 * only receives a retry instruction.
 */
export default function RemoteCredentialCard({
  request,
  onSaved,
  onDismiss,
}: {
  request: RemoteCredentialRequest;
  onSaved: () => void;
  onDismiss: () => void;
}) {
  const [value, setValue] = useState('');
  const [passphrase, setPassphrase] = useState('');
  const [certificate, setCertificate] = useState('');
  const [trusted, setTrusted] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const needsTrust = Boolean(request.fingerprint);
  const needsCredential = request.kind === 'credential';

  const submit = async () => {
    setError(null);
    if (needsTrust && !trusted) {
      setError('Confirm the host fingerprint before connecting.');
      return;
    }
    if (needsCredential && !value.trim()) {
      setError(request.auth_kind === 'key' ? 'Paste the private key.' : 'Enter the password.');
      return;
    }
    setBusy(true);
    try {
      if (needsTrust && request.fingerprint) {
        await remoteServerTrust(request.server_id, request.fingerprint);
      }
      if (needsCredential) {
        await remoteServerStoreCredential({
          serverId: request.server_id,
          authKind: request.auth_kind,
          privateKey: request.auth_kind === 'key' ? value : undefined,
          passphrase: request.auth_kind === 'key' ? passphrase : undefined,
          certificate: request.auth_kind === 'key' ? certificate : undefined,
          password: request.auth_kind === 'password' ? value : undefined,
        });
      }
      setValue('');
      setPassphrase('');
      onSaved();
    } catch (cause) {
      const text = cause instanceof Error ? cause.message : String(cause ?? '');
      setError(text.trim() || 'The credential could not be stored.');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="haru-question" data-variant="docked" role="group" aria-label="Remote credential">
      <div className="haru-question-head">
        <span className="haru-question-title">Remote access</span>
        <span className="haru-question-count">{request.server_name}</span>
      </div>

      <div className="haw-remote-card">
        <div className="haw-remote-card__target">
          <span className="haw-remote-card__mark" aria-hidden="true">
            <PhosphorIcon
              icon={needsCredential ? Key01Icon : ShieldCheck01Icon}
              size={16}
              strokeWidth={1.6}
              color="currentColor"
            />
          </span>
          <div>
            <strong>
              {needsCredential
                ? `Credential needed for ${request.server_name}`
                : `Trust ${request.server_name}?`}
            </strong>
            <span>
              {request.username}@{request.host}:{request.port}
            </span>
          </div>
        </div>

        <p className="haw-remote-card__note">
          <PhosphorIcon icon={LockPasswordIcon} size={12} strokeWidth={1.7} color="currentColor" />
          Stored encrypted on this machine. The agent only sees a server reference, never the key or password.
        </p>

        {needsCredential && (
          <div className="haw-remote-card__fields">
            <label htmlFor="haw-remote-credential">
              {request.auth_kind === 'key' ? 'Private key' : 'Password'}
            </label>
            {request.auth_kind === 'key' ? (
              <textarea
                id="haw-remote-credential"
                value={value}
                onChange={(event) => setValue(event.target.value)}
                placeholder={'-----BEGIN OPENSSH PRIVATE KEY-----'}
                spellCheck={false}
                autoComplete="off"
                rows={6}
              />
            ) : (
              <input
                id="haw-remote-credential"
                type="password"
                value={value}
                onChange={(event) => setValue(event.target.value)}
                autoComplete="new-password"
                placeholder="SSH password"
              />
            )}
            {request.auth_kind === 'key' && (
              <>
                <input
                  type="password"
                  value={passphrase}
                  onChange={(event) => setPassphrase(event.target.value)}
                  autoComplete="new-password"
                  placeholder="Key passphrase (if encrypted)"
                  aria-label="Key passphrase"
                />
                <textarea
                  value={certificate}
                  onChange={(event) => setCertificate(event.target.value)}
                  placeholder="OpenSSH certificate (optional)"
                  spellCheck={false}
                  autoComplete="off"
                  rows={3}
                  aria-label="OpenSSH certificate"
                />
              </>
            )}
          </div>
        )}

        {request.fingerprint && (
          <div className="haw-remote-card__fingerprint">
            <span>Host key fingerprint</span>
            <code>{request.fingerprint}</code>
            <label>
              <input
                type="checkbox"
                checked={trusted}
                onChange={(event) => setTrusted(event.target.checked)}
              />
              I trust this fingerprint
            </label>
          </div>
        )}

        {!needsCredential && !request.fingerprint && (
          <div className="haw-remote-card__warning">
            <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.7} color="currentColor" />
            The server did not present a host key. Try again from Settings → Servers.
          </div>
        )}

        {error && <div className="haw-remote-card__error" role="alert">{error}</div>}

        <div className="haw-remote-card__actions">
          <button type="button" className="haru-question-dismiss" onClick={onDismiss} disabled={busy}>
            Not now
          </button>
          <button
            type="button"
            className="haru-question-submit"
            disabled={busy || (needsCredential && !value.trim()) || (needsTrust && !trusted)}
            onClick={() => void submit()}
          >
            {busy ? 'Saving…' : needsCredential ? 'Save & retry' : 'Trust & retry'}
          </button>
        </div>
      </div>
    </div>
  );
}
