import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  CopyIcon as Copy01Icon,
  LinkIcon as Link01Icon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { Loader } from '../../packages/motion/primitives/Loader';
import { copyText } from '../chat/copy';
import { invalidateProviderModelCatalog } from '../../lib/api/providers';
import { F, friendlyProviderError } from './shared';
import {
  providerAuthCancel,
  providerAuthLogout,
  providerAuthPoll,
  providerAuthRespond,
  providerAuthStart,
  providerAuthStatus,
  type ProviderAuthMethod,
  type ProviderAuthState,
} from '../../lib/api/providerAuth';

/**
 * One provider account card for every provider that exposes an auth method.
 *
 * The backend owns the flow and the provider driver; this component only renders
 * `ProviderAuthState` and posts the user's actions. It never sees a credential,
 * token or device secret beyond the one-time code the provider itself shows.
 */

export interface ProviderAccountCardProps {
  provider: string;
  label?: string;
  accentHex: string;
  onConnected?: () => void;
  /** Neutral chrome for the providers detail pane; avoids a second accent box. */
  quiet?: boolean;
  /**
   * Hide the duplicate icon/name/phase heading when the parent already rendered
   * the selected provider. Defaults to true so onboarding is unchanged.
   */
  showHeading?: boolean;
  /**
   * Hide the method blurb when the parent already rendered a provider-specific
   * description. Defaults to true so onboarding is unchanged.
   */
  showMethodDescription?: boolean;
}

function methodFor(state: ProviderAuthState): ProviderAuthMethod | undefined {
  return (
    state.methods.find((method) => method.kind === 'device') ??
    state.methods.find((method) => method.kind === 'api_key') ??
    state.methods.find((method) => method.kind !== 'external')
  );
}

const PHASE_LABEL: Record<string, string> = {
  idle: 'Not connected',
  starting: 'Starting',
  waiting: 'Waiting',
  verifying: 'Verifying',
  succeeded: 'Connected',
  failed: 'Failed',
  cancelled: 'Cancelled',
};

export default function ProviderAccountCard({
  provider,
  label,
  accentHex,
  onConnected,
  quiet = false,
  showHeading = true,
  showMethodDescription = true,
}: ProviderAccountCardProps) {
  const [state, setState] = useState<ProviderAuthState | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [values, setValues] = useState<Record<string, string>>({});
  const pollTimer = useRef<number | null>(null);

  const stopPolling = useCallback(() => {
    if (pollTimer.current !== null) {
      window.clearInterval(pollTimer.current);
      pollTimer.current = null;
    }
  }, []);

  const load = useCallback(async () => {
    try {
      const next = await providerAuthStatus(provider);
      setState(next);
      setError(null);
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    }
  }, [provider]);

  useEffect(() => {
    void load();
    return stopPolling;
  }, [load, stopPolling]);

  // A new interaction is a new form. Keeping values across provider steps would
  // let a secret typed for one provider be submitted to another. Layout effect:
  // the reset must finish before the credential form can paint, otherwise a
  // fast first keystroke can be wiped by the effect that follows the state swap.
  useLayoutEffect(() => {
    setValues({});
  }, [provider, state?.flow_id, state?.interaction?.id]);

  // A device flow is waiting for the provider to approve it. Poll while the
  // card is mounted; the backend settles the state machine on success/failure.
  useEffect(() => {
    stopPolling();
    if (!state || state.phase !== 'waiting' || !state.flow_id) return;
    if (state.interaction?.type !== 'device_code') return;
    const flowId = state.flow_id;
    pollTimer.current = window.setInterval(() => {
      void providerAuthPoll(provider, flowId)
        .then((next) => {
          setState(next);
          if (next.phase === 'succeeded') {
            stopPolling();
            invalidateProviderModelCatalog(provider);
            onConnected?.();
          }
          if (next.phase === 'failed' || next.phase === 'cancelled') {
            stopPolling();
            if (next.message) setError(next.message);
          }
        })
        .catch((cause) => {
          stopPolling();
          setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
        });
    }, 2500);
    return stopPolling;
  }, [provider, state, stopPolling, onConnected]);

  const start = async (method: ProviderAuthMethod) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const next = await providerAuthStart(provider, method.id);
      setState(next);
      if (next.phase === 'failed' && next.message) setError(next.message);
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  };

  const cancel = async () => {
    if (!state?.flow_id || busy) return;
    setBusy(true);
    setError(null);
    try {
      setState(await providerAuthCancel(provider, state.flow_id));
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  };

  const submitCredentials = async () => {
    const interaction = state?.interaction;
    if (busy || !state?.flow_id || interaction?.type !== 'credentials') return;
    if (interaction.fields.some((field) => !values[field.name]?.trim())) {
      setError('Fill in every field before continuing.');
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = await providerAuthRespond(provider, state.flow_id, interaction.id, {
        type: 'credentials',
        values,
      });
      setState(next);
      if (next.phase === 'succeeded') {
        invalidateProviderModelCatalog(provider);
        onConnected?.();
      }
      if (next.phase === 'failed' && next.message) setError(next.message);
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  };

  const disconnect = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      setState(await providerAuthLogout(provider));
      invalidateProviderModelCatalog(provider);
      onConnected?.();
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  };

  const copyCode = async () => {
    if (!state || state.interaction?.type !== 'device_code') return;
    const ok = await copyText(state.interaction.user_code);
    setCopied(ok);
    if (ok) window.setTimeout(() => setCopied(false), 1600);
  };

  const connected = Boolean(state?.account) || state?.phase === 'succeeded';
  const active = Boolean(state && ['starting', 'waiting', 'verifying'].includes(state.phase));
  const cancelled = state?.phase === 'cancelled';
  const deviceInteraction =
    state?.interaction?.type === 'device_code' ? state.interaction : null;
  const credentialInteraction =
    state?.interaction?.type === 'credentials' ? state.interaction : null;
  const method = state ? methodFor(state) : undefined;
  const name = label ?? 'OpenCode account';

  return (
    <div
      data-testid="provider-account-card"
      data-provider={provider}
      data-presentation={showHeading ? 'card' : 'inline'}
      style={{
        padding: quiet ? '4px 0 0' : '12px 14px',
        borderRadius: quiet ? 0 : 12,
        border: quiet ? 'none' : '1px solid color-mix(in srgb, var(--accent) 24%, var(--border))',
        background: quiet ? 'transparent' : 'color-mix(in srgb, var(--accent) 5%, var(--bg-base))',
        marginBottom: quiet ? 0 : 10,
      }}
    >
      {showHeading && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <PhosphorIcon icon={Link01Icon} size={14} strokeWidth={1.6} color={accentHex} />
          <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)', fontFamily: F.sans }}>
            {name}
          </span>
          <span
            data-testid="provider-account-phase"
            style={{
              fontSize: 'var(--font-3xs)',
              fontFamily: F.dot,
              color: connected ? 'var(--success)' : 'var(--text-dim)',
              padding: '1px 6px',
              borderRadius: 5,
              background: 'var(--bg-active)',
            }}
          >
            {PHASE_LABEL[state?.phase ?? 'idle'] ?? state?.phase ?? 'idle'}
          </span>
          {connected && (
            <button
              type="button"
              onClick={() => void disconnect()}
              disabled={busy}
              style={{
                marginLeft: 'auto',
                border: 'none',
                background: 'transparent',
                color: 'var(--text-dim)',
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: busy ? 'default' : 'pointer',
                padding: 0,
              }}
            >
              disconnect
            </button>
          )}
        </div>
      )}

      {cancelled ? (
        <div
          role="status"
          style={{
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'flex-start',
            gap: 8,
            marginTop: showHeading ? 9 : 0,
            padding: '10px 11px',
            borderRadius: 'var(--radius-input)',
            border: '1px solid var(--border-subtle)',
            background: 'var(--bg-surface)',
            color: 'var(--text-muted)',
            fontSize: 'var(--font-2xs)',
            fontFamily: F.sans,
            lineHeight: 1.5,
          }}
        >
          <span>Connection cancelled. No credential was saved.</span>
          {method && (
            <button
              type="button"
              onClick={() => void start(method)}
              disabled={busy}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 6,
                height: 30,
                padding: '0 12px',
                borderRadius: 'var(--radius-input)',
                border: 'none',
                background: busy ? 'var(--bg-active)' : accentHex,
                color: busy ? 'var(--text-dim)' : 'var(--bg-base)',
                fontSize: 'var(--font-2xs)',
                fontFamily: F.sans,
                fontWeight: 500,
                cursor: busy ? 'default' : 'pointer',
              }}
            >
              {busy ? <Loader size={3} gap={2} /> : null}
              {busy ? 'Startingâ€¦' : 'Start again'}
            </button>
          )}
        </div>
      ) : connected ? (
        <div style={{ marginTop: 6, fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 5, color: 'var(--text-main)' }}>
            <PhosphorIcon icon={CheckmarkCircle02Icon} size={12} strokeWidth={1.8} color="var(--success)" />
            {state?.account || 'Signed in'}
          </div>
          <div style={{ marginTop: 2, color: 'var(--text-dim)' }}>
            {provider === 'opencode'
              ? 'OpenCode models are available in the model picker.'
              : 'This account is available to the agent.'}
          </div>
        </div>
      ) : active && credentialInteraction ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void submitCredentials();
          }}
          style={{ marginTop: 8, display: 'flex', flexDirection: 'column', gap: 7 }}
        >
          {credentialInteraction.fields.map((field) => (
            <label
              key={field.name}
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 3,
                fontSize: 'var(--font-3xs)',
                color: 'var(--text-dim)',
                fontFamily: F.sans,
              }}
            >
              {field.label}
              <input
                data-testid={`provider-account-credential-${field.name}`}
                type={field.secret ? 'password' : 'text'}
                value={values[field.name] ?? ''}
                onChange={(event) => {
                  setValues((current) => ({ ...current, [field.name]: event.target.value }));
                  if (error) setError(null);
                }}
                autoComplete="off"
                spellCheck={false}
                style={{
                  height: 30,
                  borderRadius: 7,
                  border: '1px solid var(--border-subtle)',
                  background: 'var(--bg-surface)',
                  color: 'var(--text-main)',
                  padding: '0 8px',
                  fontFamily: 'var(--font-mono)',
                  fontSize: 'var(--font-2xs)',
                }}
              />
            </label>
          ))}
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <button
              type="submit"
              data-testid="provider-account-submit"
              disabled={busy}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 6,
                height: 30,
                padding: '0 12px',
                borderRadius: 'var(--radius-input)',
                border: 'none',
                background: busy ? 'var(--bg-active)' : accentHex,
                color: busy ? 'var(--text-dim)' : 'var(--bg-base)',
                fontSize: 'var(--font-2xs)',
                fontFamily: F.sans,
                fontWeight: 500,
                cursor: busy ? 'default' : 'pointer',
              }}
            >
              {busy ? <Loader size={3} gap={2} /> : null}
              {busy ? 'Checkingâ€¦' : 'Connect'}
            </button>
            <button
              type="button"
              onClick={() => void cancel()}
              disabled={busy}
              style={{
                border: '1px solid var(--border-subtle)',
                background: 'transparent',
                color: 'var(--text-muted)',
                borderRadius: 7,
                padding: '4px 9px',
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: busy ? 'default' : 'pointer',
              }}
            >
              cancel
            </button>
          </div>
        </form>
      ) : active && deviceInteraction ? (
        <div style={{ marginTop: 8 }}>
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              padding: '8px 10px',
              borderRadius: 'var(--radius-input)',
              background: 'var(--bg-surface)',
              border: '1px solid var(--border-subtle)',
            }}
          >
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>code</span>
            <code
              data-testid="provider-account-code"
              style={{
                fontSize: 'var(--font-sm)',
                letterSpacing: '0.08em',
                color: 'var(--text-main)',
                fontFamily: 'var(--font-mono)',
              }}
            >
              {deviceInteraction.user_code}
            </code>
            <button
              type="button"
              onClick={() => void copyCode()}
              style={{
                marginLeft: 'auto',
                display: 'inline-flex',
                alignItems: 'center',
                gap: 5,
                border: 'none',
                background: 'transparent',
                color: 'var(--text-muted)',
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: 'pointer',
              }}
            >
              <PhosphorIcon icon={Copy01Icon} size={11} strokeWidth={1.8} color="currentColor" />
              {copied ? 'copied' : 'copy'}
            </button>
            <button
              type="button"
              onClick={() => void openUrl(deviceInteraction.url).catch(() => {})}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 4,
                border: 'none',
                background: 'transparent',
                color: accentHex,
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: 'pointer',
              }}
            >
              open
              <PhosphorIcon icon={ArrowUpRight01Icon} size={11} strokeWidth={1.8} color="currentColor" />
            </button>
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 9 }}>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
              <Loader size={3} gap={2} />
              waiting for approval
            </span>
            <button
              type="button"
              onClick={() => void cancel()}
              disabled={busy}
              style={{
                marginLeft: 'auto',
                border: '1px solid var(--border-subtle)',
                background: 'transparent',
                color: 'var(--text-muted)',
                borderRadius: 7,
                padding: '3px 8px',
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: busy ? 'default' : 'pointer',
              }}
            >
              cancel
            </button>
          </div>
        </div>
      ) : (
        <div style={{ marginTop: 6 }}>
          {showMethodDescription && (
            <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: F.sans, lineHeight: 1.55 }}>
              {method?.description || 'Sign in to use this provider in the model picker.'}
            </div>
          )}
          {method?.kind === 'api_key' && method.help_url && (
            <button
              type="button"
              onClick={() => void openUrl(method.help_url!).catch(() => {})}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 4,
                marginTop: 6,
                border: 'none',
                background: 'transparent',
                color: 'var(--text-muted)',
                fontSize: 'var(--font-3xs)',
                fontFamily: F.sans,
                cursor: 'pointer',
                padding: 0,
              }}
            >
              Open API keys
              <PhosphorIcon icon={ArrowUpRight01Icon} size={10} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: 9 }}>
            <button
              type="button"
              data-testid="provider-account-signin"
              onClick={() => method && void start(method)}
              disabled={busy || !method || !state}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 6,
                height: 32,
                padding: '0 12px',
                borderRadius: 'var(--radius-input)',
                border: 'none',
                background: busy || !method ? 'var(--bg-active)' : accentHex,
                color: busy || !method ? 'var(--text-dim)' : 'var(--bg-base)',
                fontSize: 'var(--font-2xs)',
                fontFamily: F.sans,
                fontWeight: 500,
                cursor: busy || !method ? 'default' : 'pointer',
              }}
            >
              {busy || active ? <Loader size={3} gap={2} /> : null}
              {active ? 'Workingâ€¦' : method?.kind === 'api_key' ? 'Connect' : 'Sign in'}
            </button>
            {state?.message && !error && (
              <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
                {state.message}
              </span>
            )}
          </div>
        </div>
      )}

      {error && (
        <div
          role="alert"
          style={{
            display: 'flex',
            alignItems: 'flex-start',
            gap: 5,
            marginTop: 7,
            color: 'var(--error)',
            fontSize: 'var(--font-3xs)',
            fontFamily: F.sans,
            lineHeight: 1.45,
          }}
        >
          <PhosphorIcon icon={AlertCircleIcon} size={11} strokeWidth={1.8} color="currentColor" />
          {error}
        </div>
      )}
    </div>
  );
}