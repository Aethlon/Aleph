import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Modal } from '../../packages/ui/primitives/Modal';
import {
  ArrowSquareOutIcon as LinkSquare02Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  CopyIcon,
  GithubLogoIcon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import { openExternalUrl } from '../../lib/api/system';
import {
  scmGithubDevicePoll,
  scmGithubDeviceStart,
  type ScmOAuthDeviceStart,
  type ScmProviderConnection,
} from '../../lib/api/scm';
import { describeGithubOAuthError } from '../../lib/githubOAuth';

interface GitHubConnectModalProps {
  open: boolean;
  onClose: () => void;
  onConnected: (connection: ScmProviderConnection) => void;
}

type Phase = 'starting' | 'waiting' | 'success' | 'error';

/**
 * GitHub OAuth Device Flow sign-in for Source Control. Starts the flow through
 * the Aleph dashboard broker, opens the browser, then polls until the user
 * approves. The access token is stored encrypted by the Rust SCM credential
 * store and is never exposed to the frontend.
 */
export default function GitHubConnectModal({
  open,
  onClose,
  onConnected,
}: GitHubConnectModalProps) {
  const [phase, setPhase] = useState<Phase>('starting');
  const [flow, setFlow] = useState<ScmOAuthDeviceStart | null>(null);
  const [connection, setConnection] = useState<ScmProviderConnection | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const pollingRef = useRef(false);
  const onConnectedRef = useRef(onConnected);
  onConnectedRef.current = onConnected;

  const startFlow = useCallback(async () => {
    setPhase('starting');
    setFlow(null);
    setConnection(null);
    setError(null);
    setCopied(false);
    try {
      // The backend broker owns the Aleph OAuth app; local Client ID fallback
      // is only used when one was configured in Settings.
      const started = await scmGithubDeviceStart('', 'github.com');
      setFlow(started);
      setPhase('waiting');
      void openExternalUrl(started.verificationUrl).catch(() => {});
    } catch (cause) {
      setError(describeGithubOAuthError(cause));
      setPhase('error');
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    void startFlow();
  }, [open, startFlow]);

  useEffect(() => {
    if (!open || phase !== 'waiting' || !flow) return;
    let cancelled = false;
    let timer: number | undefined;
    const intervalMs = Math.max(flow.intervalSecs || 5, 3) * 1000;
    const expiresAt = Date.now() + Math.max(flow.expiresInSecs || 900, 30) * 1000;

    const tick = async () => {
      if (cancelled) return;
      if (Date.now() >= expiresAt) {
        setError('The GitHub device code expired. Retry to get a new code.');
        setPhase('error');
        return;
      }
      if (pollingRef.current) {
        timer = window.setTimeout(() => void tick(), intervalMs);
        return;
      }
      pollingRef.current = true;
      try {
        const conn = await scmGithubDevicePoll(flow.flowId);
        if (cancelled) return;
        if (conn) {
          setConnection(conn);
          setPhase('success');
          onConnectedRef.current(conn);
          return;
        }
        timer = window.setTimeout(() => void tick(), intervalMs);
      } catch (cause) {
        if (cancelled) return;
        setError(describeGithubOAuthError(cause));
        setPhase('error');
      } finally {
        pollingRef.current = false;
      }
    };

    timer = window.setTimeout(() => void tick(), Math.min(intervalMs, 2500));
    return () => {
      cancelled = true;
      if (timer) window.clearTimeout(timer);
    };
  }, [open, phase, flow]);

  const copyCode = async () => {
    if (!flow?.userCode) return;
    try {
      await navigator.clipboard.writeText(flow.userCode);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      /* clipboard unavailable; the code stays visible */
    }
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title="Connect GitHub"
      ariaLabel="Connect GitHub"
      style={{ width: 440, padding: '18px 20px 18px' }}
    >
      <div className="haru-scm-oauth-modal">
        {phase === 'starting' && (
          <div className="haru-scm-oauth-state">
            <span className="haru-scm-oauth-icon" aria-hidden="true">
              <PhosphorIcon icon={GithubLogoIcon} size={22} strokeWidth={1.6} color="currentColor" />
            </span>
            <p className="haru-scm-oauth-title">Starting GitHub sign-in…</p>
            <p className="haru-scm-oauth-desc">
              Requesting a one-time device code from GitHub.
            </p>
          </div>
        )}

        {phase === 'waiting' && flow && (
          <div className="haru-scm-oauth-state">
            <span className="haru-scm-oauth-icon" aria-hidden="true">
              <PhosphorIcon icon={GithubLogoIcon} size={22} strokeWidth={1.6} color="currentColor" />
            </span>
            <p className="haru-scm-oauth-title">Authorize Aleph in your browser</p>
            <p className="haru-scm-oauth-desc">
              Enter this one-time code on GitHub. This window updates automatically once you approve.
            </p>
            <div className="haru-scm-oauth-code-row">
              <code className="haru-scm-oauth-code" aria-label="GitHub device code">
                {flow.userCode}
              </code>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-xs"
                onClick={() => void copyCode()}
              >
                <PhosphorIcon icon={CopyIcon} size={12} strokeWidth={1.6} color="currentColor" />
                {copied ? 'Copied' : 'Copy'}
              </button>
            </div>
            <div className="haru-scm-oauth-actions">
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-primary"
                onClick={() => void openExternalUrl(flow.verificationUrl).catch(() => {})}
              >
                <PhosphorIcon icon={LinkSquare02Icon} size={12} strokeWidth={1.6} color="currentColor" />
                Open GitHub
              </button>
              <span className="haru-scm-oauth-wait" role="status">
                Waiting for authorization…
              </span>
            </div>
            <p className="haru-scm-oauth-hint">
              Verification URL: <code>{flow.verificationUrl}</code>
            </p>
          </div>
        )}

        {phase === 'success' && connection && (
          <div className="haru-scm-oauth-state">
            <span className="haru-scm-oauth-icon success" aria-hidden="true">
              <PhosphorIcon icon={CheckmarkCircle01Icon} size={24} strokeWidth={1.6} color="currentColor" />
            </span>
            <p className="haru-scm-oauth-title">
              Connected as {connection.account ? `@${connection.account}` : connection.host}
            </p>
            <p className="haru-scm-oauth-desc">
              Token encrypted in the Aleph credential store and mirrored to your OS Git credential helper.
            </p>
            <div className="haru-scm-oauth-actions end">
              <button type="button" className="haru-scm-btn haru-scm-btn-primary" onClick={onClose}>
                Done
              </button>
            </div>
          </div>
        )}

        {phase === 'error' && (
          <div className="haru-scm-oauth-state">
            <span className="haru-scm-oauth-icon error" aria-hidden="true">
              <PhosphorIcon icon={Alert02Icon} size={24} strokeWidth={1.6} color="currentColor" />
            </span>
            <p className="haru-scm-oauth-title">GitHub sign-in failed</p>
            <p className="haru-scm-oauth-desc" role="alert">
              {error}
            </p>
            <div className="haru-scm-oauth-actions end">
              <button type="button" className="haru-scm-btn" onClick={onClose}>
                Close
              </button>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-primary"
                onClick={() => void startFlow()}
              >
                Retry
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}
