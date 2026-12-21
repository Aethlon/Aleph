import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from 'react';
import { motion, useReducedMotion } from 'framer-motion';
import {
  EnvelopeSimpleIcon,
  EyeIcon,
  EyeSlashIcon,
  KeyIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { toast } from 'sonner';
import WindowControls from '../components/WindowControls';
import { Toaster } from '../components/ui/sonner';
import { PhosphorIcon } from '../components/PhosphorIcon';
import ProgressDots from '../components/agentic/ProgressDots';
import { ensureWindowChrome } from '../lib/windowChrome';
import {
  alephAuthSignIn,
  alephAuthSignOut,
  alephAuthStatus,
  type AlephAuthUser,
} from './alephAuthApi';
import {
  ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT,
  broadcastSignOut,
  subscribeSignOut,
} from './authEvents';
import { clearSensitiveWorkspaceState } from './clearWorkspaceState';
import { setAlephUser } from './authUser';
import './auth.css';

export type AlephAuthSurface = 'ide' | 'agent' | 'crew' | 'vanta';

export interface AlephAuthGateProps {
  children: ReactNode;
  surface: AlephAuthSurface;
  /**
   * Called once the gate has verified a valid Aleph user, before the
   * authenticated subtree mounts. A returned function is invoked when the
   * workspace unmounts on sign-out/expiry/invalid session.
   */
  onAuthenticated?: () => void | (() => void);
}

type Phase =
  | { kind: 'checking' }
  | { kind: 'authenticated'; user: AlephAuthUser }
  | { kind: 'signin'; notice: string | null; error: string | null }
  | { kind: 'error'; message: string };

const REVALIDATE_INTERVAL_MS = 60_000;
const EMAIL_PATTERN = /^\S+@\S+\.\S+$/;
const EASE = [0.16, 1, 0.3, 1] as const;
const DASHBOARD_URL = 'https://aleph.aethlon.xyz';

/** Keep backend messages bounded and single-line; never log or JSON-dump. */
function safeErrorMessage(cause: unknown, fallback: string): string {
  let raw = '';
  if (typeof cause === 'string') raw = cause;
  else if (cause instanceof Error && typeof cause.message === 'string') raw = cause.message;
  else if (
    cause &&
    typeof cause === 'object' &&
    typeof (cause as { message?: unknown }).message === 'string'
  ) {
    raw = (cause as { message: string }).message;
  }
  let stripped = '';
  for (let i = 0; i < raw.length; i += 1) {
    const code = raw.charCodeAt(i);
    stripped += code <= 0x1f || code === 0x7f ? ' ' : raw[i];
  }
  const clean = stripped.replace(/\s+/g, ' ').trim();
  if (!clean) return fallback;
  return clean.length > 240 ? `${clean.slice(0, 239)}…` : clean;
}

function openExternal(url: string) {
  void openUrl(url).catch(() => {
    /* external links must never break the gate */
  });
}

/**
 * Full-screen split auth frame: dark form panel on the left, the mirrored
 * Aleph backdrop image on the right (matches the dashboard auth pages).
 */
function AuthFrame({
  surface,
  children,
}: {
  surface: AlephAuthSurface;
  children: ReactNode;
}) {
  const reduceMotion = useReducedMotion();
  const customWindow = surface !== 'vanta';
  return (
    <div className="aleph-auth-screen" data-surface={surface}>
      {customWindow && (
        <div className="aleph-auth-titlebar" data-tauri-drag-region>
          <div className="aleph-auth-no-drag">
            <WindowControls />
          </div>
        </div>
      )}
      <motion.div
        className="aleph-auth-frame"
        initial={reduceMotion ? false : { opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.24, ease: EASE }}
      >
        <section className="aleph-auth-panel">
          <div className="aleph-auth-panel-main">{children}</div>
        </section>
        <aside className="aleph-auth-media" aria-hidden="true">
          <img
            className="aleph-auth-media-img"
            src="/auth-visual.png"
            alt=""
            draggable={false}
          />
        </aside>
      </motion.div>
      <Toaster className="haru-sonner-toaster aleph-auth-toaster" />
    </div>
  );
}

function CheckingScreen({ surface }: { surface: AlephAuthSurface }) {
  return (
    <AuthFrame surface={surface}>
      <div className="aleph-auth-checking" role="status" aria-live="polite">
        <ProgressDots size={4} gap={4} style={{ color: 'var(--accent)' }} />
        <span>Checking your Aleph account…</span>
      </div>
    </AuthFrame>
  );
}

function ErrorScreen({
  surface,
  message,
  busy,
  onRetry,
}: {
  surface: AlephAuthSurface;
  message: string;
  busy: boolean;
  onRetry: () => void;
}) {
  return (
    <AuthFrame surface={surface}>
      <div className="aleph-auth-heading">
        <h1 className="aleph-auth-title">Could not verify your Aleph account</h1>
        <p className="aleph-auth-subtitle">
          Aleph stays locked until your account can be verified.
        </p>
      </div>
      <div className="aleph-auth-message aleph-auth-message--error" role="alert">
        <PhosphorIcon icon={WarningCircleIcon} size={16} strokeWidth={1.8} color="currentColor" />
        <span>{message}</span>
      </div>
      <button
        type="button"
        className="aleph-auth-primary"
        disabled={busy}
        onClick={onRetry}
      >
        {busy ? 'Checking…' : 'Retry'}
      </button>
    </AuthFrame>
  );
}

function SignInScreen({
  surface,
  notice,
  phaseError,
  email,
  password,
  showPassword,
  busy,
  signingOut,
  formError,
  onEmailChange,
  onPasswordChange,
  onTogglePassword,
  onSubmit,
}: {
  surface: AlephAuthSurface;
  notice: string | null;
  phaseError: string | null;
  email: string;
  password: string;
  showPassword: boolean;
  busy: boolean;
  signingOut: boolean;
  formError: string | null;
  onEmailChange: (value: string) => void;
  onPasswordChange: (value: string) => void;
  onTogglePassword: () => void;
  onSubmit: (event: FormEvent<HTMLFormElement>) => void;
}) {
  const disabled = busy || signingOut;
  const errorText = formError || phaseError;
  const emailError = Boolean(errorText) && /valid email address/i.test(errorText ?? '');
  const passwordError = Boolean(errorText) && !emailError;
  const passwordRef = useRef<HTMLLabelElement>(null);
  const lastErrorRef = useRef<string | null>(null);

  // Wrong password / credential errors shake only the password field.
  useEffect(() => {
    if (!errorText) {
      lastErrorRef.current = null;
      return;
    }
    if (lastErrorRef.current === errorText) return;
    lastErrorRef.current = errorText;
    if (!passwordError) return;
    const el = passwordRef.current;
    if (!el) return;
    el.classList.remove('aleph-auth-shake');
    // Restart the keyframes even on repeated failures.
    void el.offsetWidth;
    el.classList.add('aleph-auth-shake');
  }, [errorText, passwordError]);

  return (
    <AuthFrame surface={surface}>
      <div className="aleph-auth-heading">
        <h1 className="aleph-auth-title">Sign in to Aleph</h1>
        <p className="aleph-auth-subtitle">
          Your workspace, devices and Crew are waiting.
        </p>
      </div>

      {notice && !errorText && (
        <div className="aleph-auth-message aleph-auth-message--notice" role="status">
          <span>{notice}</span>
        </div>
      )}

      <form className="aleph-auth-form" onSubmit={onSubmit} noValidate>
        <label
          className={`aleph-auth-field${emailError ? ' aleph-auth-field--error' : ''}`}
        >
          <span className="aleph-auth-label">Email</span>
          <span className="aleph-auth-input-wrap">
            <span className="aleph-auth-input-icon" aria-hidden="true">
              <PhosphorIcon
                icon={EnvelopeSimpleIcon}
                size={15}
                strokeWidth={1.7}
                color="currentColor"
              />
            </span>
            <input
              className="aleph-auth-input aleph-auth-input--icon"
              type="email"
              name="email"
              value={email}
              onChange={(event) => onEmailChange(event.target.value)}
              placeholder="Enter your email"
              autoComplete="email"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              disabled={disabled}
              required
            />
          </span>
        </label>

        <label
          ref={passwordRef}
          className={`aleph-auth-field${passwordError ? ' aleph-auth-field--error' : ''}`}
          onAnimationEnd={(event) => {
            if (event.animationName === 'aleph-auth-shake') {
              event.currentTarget.classList.remove('aleph-auth-shake');
            }
          }}
        >
          <span className="aleph-auth-label">Password</span>
          <span className="aleph-auth-input-wrap">
            <span className="aleph-auth-input-icon" aria-hidden="true">
              <PhosphorIcon icon={KeyIcon} size={15} strokeWidth={1.7} color="currentColor" />
            </span>
            <input
              className="aleph-auth-input aleph-auth-input--icon aleph-auth-password-input"
              type={showPassword ? 'text' : 'password'}
              name="password"
              value={password}
              onChange={(event) => onPasswordChange(event.target.value)}
              placeholder="Enter your password"
              autoComplete="current-password"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
              disabled={disabled}
              required
            />
            <button
              type="button"
              className="aleph-auth-eye"
              onClick={onTogglePassword}
              disabled={disabled}
              aria-label={showPassword ? 'Hide password' : 'Show password'}
              aria-pressed={showPassword}
              title={showPassword ? 'Hide password' : 'Show password'}
            >
              <PhosphorIcon
                icon={showPassword ? EyeIcon : EyeSlashIcon}
                size={17}
                strokeWidth={1.7}
                color="currentColor"
              />
            </button>
          </span>
          <span className="aleph-auth-forgot-row">
            <button
              type="button"
              className="aleph-auth-link"
              onClick={() => openExternal(`${DASHBOARD_URL}/forgot-password`)}
            >
              Forgot password?
            </button>
          </span>
        </label>

        {errorText && (
          <div className="aleph-auth-message aleph-auth-message--error" role="alert">
            <PhosphorIcon
              icon={WarningCircleIcon}
              size={16}
              strokeWidth={1.8}
              color="currentColor"
            />
            <span>{errorText}</span>
          </div>
        )}

        <button type="submit" className="aleph-auth-primary" disabled={disabled}>
          <PhosphorIcon icon={KeyIcon} size={15} strokeWidth={1.8} color="currentColor" />
          {busy ? 'Signing in…' : 'Sign in'}
        </button>

        <button
          type="button"
          className="aleph-auth-reset-link"
          disabled={disabled}
          onClick={() => openExternal(`${DASHBOARD_URL}/forgot-password`)}
        >
          Can&apos;t sign in? <strong>Reset password</strong>
        </button>
      </form>

      <p className="aleph-auth-footnote">
        New to Aleph? Create your account in the Aleph dashboard, then sign in here.
      </p>
    </AuthFrame>
  );
}

/**
 * Desktop Aleph account gate.
 *
 * No workspace subtree is mounted and no workspace fetch/bridge is started
 * until `aleph_auth_status` (or a successful sign-in) proves a non-empty Aleph
 * user. Any rejection, malformed response, expiry, account change or sign-out
 * unmounts the subtree immediately, clears sensitive stores, and stays closed.
 */
export default function AlephAuthGate({
  children,
  surface,
  onAuthenticated,
}: AlephAuthGateProps) {
  const [phase, setPhase] = useState<Phase>({ kind: 'checking' });
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [signingOut, setSigningOut] = useState(false);
  const [signOutToastTick, setSignOutToastTick] = useState(0);

  const phaseRef = useRef<Phase>(phase);
  phaseRef.current = phase;
  const onAuthenticatedRef = useRef(onAuthenticated);
  onAuthenticatedRef.current = onAuthenticated;
  const bootCleanupRef = useRef<(() => void) | null>(null);
  const epochRef = useRef(0);
  const revalidatingRef = useRef(false);
  const signingOutRef = useRef(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    ensureWindowChrome();
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      const cleanup = bootCleanupRef.current;
      bootCleanupRef.current = null;
      if (cleanup) {
        try {
          cleanup();
        } catch {
          /* cleanup must never break unmount */
        }
      }
    };
  }, []);

  const stopBoot = useCallback(() => {
    const cleanup = bootCleanupRef.current;
    bootCleanupRef.current = null;
    if (!cleanup) return;
    try {
      cleanup();
    } catch {
      /* ignore boot cleanup failures */
    }
  }, []);

  const runBoot = useCallback(() => {
    stopBoot();
    try {
      const cleanup = onAuthenticatedRef.current?.();
      bootCleanupRef.current = typeof cleanup === 'function' ? cleanup : null;
    } catch {
      bootCleanupRef.current = null;
    }
  }, [stopBoot]);

  const invalidate = useCallback(
    (
      kind: 'signed_out' | 'expired' | 'changed' | 'offline',
      message: string,
      options: { broadcast?: boolean } = {},
    ) => {
      epochRef.current += 1;
      stopBoot();
      setAlephUser(null);
      setBusy(false);
      setFormError(null);
      setPassword('');
      void clearSensitiveWorkspaceState();
      if (options.broadcast) broadcastSignOut();
      if (kind === 'offline') {
        setPhase({ kind: 'error', message });
      } else if (kind === 'signed_out') {
        setPhase({ kind: 'signin', notice: null, error: null });
        setSignOutToastTick((value) => value + 1);
      } else {
        setPhase({ kind: 'signin', notice: message, error: null });
      }
    },
    [stopBoot],
  );

  // Initial status check. The workspace stays unmounted until it resolves to a
  // valid non-empty user; null, rejection and malformed payloads all fail closed.
  useEffect(() => {
    let cancelled = false;
    const epoch = epochRef.current;
    void (async () => {
      try {
        const user = await alephAuthStatus();
        if (cancelled || epoch !== epochRef.current) return;
        if (user) {
          setAlephUser(user);
          runBoot();
          setPhase({ kind: 'authenticated', user });
          return;
        }
        setAlephUser(null);
        void clearSensitiveWorkspaceState();
        setPhase({ kind: 'signin', notice: null, error: null });
      } catch (cause) {
        if (cancelled || epoch !== epochRef.current) return;
        setAlephUser(null);
        void clearSensitiveWorkspaceState();
        setPhase({
          kind: 'error',
          message: safeErrorMessage(
            cause,
            'Could not verify your Aleph account. Check your connection and retry.',
          ),
        });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [runBoot]);

  const revalidate = useCallback(async () => {
    const current = phaseRef.current;
    if (current.kind !== 'authenticated' || revalidatingRef.current) return;
    revalidatingRef.current = true;
    const epoch = epochRef.current;
    try {
      const user = await alephAuthStatus();
      if (epoch !== epochRef.current || phaseRef.current.kind !== 'authenticated') return;
      if (!user) {
        invalidate('expired', 'Your Aleph session expired. Sign in again.', { broadcast: true });
        return;
      }
      if (user.userId !== current.user.userId) {
        invalidate('changed', 'The signed-in Aleph account changed. Sign in again.', {
          broadcast: true,
        });
        return;
      }
      if (user.email !== current.user.email) {
        setAlephUser(user);
        setPhase({ kind: 'authenticated', user });
      }
    } catch (cause) {
      if (epoch !== epochRef.current || phaseRef.current.kind !== 'authenticated') return;
      invalidate(
        'offline',
        safeErrorMessage(
          cause,
          'Could not verify your Aleph account. Check your connection and retry.',
        ),
      );
    } finally {
      revalidatingRef.current = false;
    }
  }, [invalidate]);

  // Revalidate on focus/visibility and every minute while authenticated.
  useEffect(() => {
    if (phase.kind !== 'authenticated') return;
    const timer = window.setInterval(() => {
      void revalidate();
    }, REVALIDATE_INTERVAL_MS);
    const onFocus = () => {
      void revalidate();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') void revalidate();
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [phase.kind, revalidate]);

  // Cross-window sign-out: another window signed out, so this window must drop
  // its workspace immediately instead of waiting for its next revalidation.
  useEffect(
    () =>
      subscribeSignOut(() => {
        const current = phaseRef.current;
        if (current.kind === 'authenticated' || current.kind === 'checking') {
          invalidate('signed_out', 'You were signed out.');
        }
      }),
    [invalidate],
  );

  const retryStatus = useCallback(async () => {
    if (busy) return;
    const epoch = ++epochRef.current;
    setBusy(true);
    setFormError(null);
    setPhase({ kind: 'checking' });
    try {
      const user = await alephAuthStatus();
      if (epoch !== epochRef.current) return;
      if (user) {
        setAlephUser(user);
        runBoot();
        setPhase({ kind: 'authenticated', user });
        return;
      }
      setAlephUser(null);
      void clearSensitiveWorkspaceState();
      setPhase({ kind: 'signin', notice: null, error: null });
    } catch (cause) {
      if (epoch !== epochRef.current) return;
      setAlephUser(null);
      void clearSensitiveWorkspaceState();
      setPhase({
        kind: 'error',
        message: safeErrorMessage(
          cause,
          'Could not verify your Aleph account. Check your connection and retry.',
        ),
      });
    } finally {
      if (epoch === epochRef.current && mountedRef.current) setBusy(false);
    }
  }, [busy, runBoot]);

  useEffect(() => {
    if (signOutToastTick === 0) return;
    toast.success('You signed out.', {
      id: 'aleph-signed-out',
      description: 'Sign in again whenever you are ready to continue.',
    });
  }, [signOutToastTick]);

  const handleSignIn = useCallback(
    async (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      if (busy || signingOut) return;
      const cleanEmail = email.trim();
      const submittedPassword = password;
      // Clear the password from React/DOM state immediately, before the call.
      setPassword('');
      setShowPassword(false);
      setFormError(null);

      if (!cleanEmail || !EMAIL_PATTERN.test(cleanEmail)) {
        setFormError('Enter a valid email address.');
        return;
      }
      if (!submittedPassword) {
        setFormError('Enter your password.');
        return;
      }

      setBusy(true);
      const epoch = epochRef.current;
      try {
        const user = await alephAuthSignIn(cleanEmail, submittedPassword);
        if (epoch !== epochRef.current) return;
        if (!user) {
          setFormError('Sign-in did not complete. Check your email and password and try again.');
          return;
        }
        await clearSensitiveWorkspaceState();
        if (epoch !== epochRef.current) return;
        toast.dismiss('aleph-signed-out');
        setEmail('');
        setPassword('');
        setShowPassword(false);
        setFormError(null);
        setAlephUser(user);
        runBoot();
        setPhase({ kind: 'authenticated', user });
      } catch (cause) {
        if (epoch !== epochRef.current) return;
        setPassword('');
        setFormError(
          safeErrorMessage(cause, 'Could not sign in to Aleph. Check your connection and try again.'),
        );
      } finally {
        if (epoch === epochRef.current && mountedRef.current) setBusy(false);
      }
    },
    [busy, email, password, runBoot, signingOut],
  );

  const handleSignOut = useCallback(async () => {
    if (signingOutRef.current) return;
    signingOutRef.current = true;
    setSigningOut(true);
    setBusy(false);
    setFormError(null);
    setEmail('');
    setPassword('');
    setShowPassword(false);
    const epoch = ++epochRef.current;
    stopBoot();
    setAlephUser(null);
    // Unmount the workspace and clear sensitive UI before waiting on the
    // backend, then tell every other window to do the same.
    setPhase({ kind: 'signin', notice: null, error: null });
    setSignOutToastTick((value) => value + 1);
    void clearSensitiveWorkspaceState();
    broadcastSignOut();
    try {
      await alephAuthSignOut();
    } catch (cause) {
      if (epoch === epochRef.current && mountedRef.current) {
        setPhase({
          kind: 'signin',
          notice: null,
          error: `You are signed out on this window, but Aleph did not confirm sign-out: ${safeErrorMessage(
            cause,
            'the request failed',
          )}`,
        });
      }
    } finally {
      signingOutRef.current = false;
      if (mountedRef.current) setSigningOut(false);
    }
  }, [stopBoot]);

  // In-window sign-out request (for example the rail account menu's "Sign out"):
  // run the same teardown as the sign-out button so every window ends signed out.
  useEffect(() => {
    const onRequest = () => {
      void handleSignOut();
    };
    window.addEventListener(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT, onRequest);
    return () => window.removeEventListener(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT, onRequest);
  }, [handleSignOut]);

  if (phase.kind === 'authenticated') {
    return <>{children}</>;
  }

  if (phase.kind === 'checking') {
    return <CheckingScreen surface={surface} />;
  }

  if (phase.kind === 'error') {
    return (
      <ErrorScreen
        surface={surface}
        message={phase.message}
        busy={busy}
        onRetry={() => void retryStatus()}
      />
    );
  }

  return (
    <SignInScreen
      surface={surface}
      notice={phase.notice}
      phaseError={phase.error}
      email={email}
      password={password}
      showPassword={showPassword}
      busy={busy}
      signingOut={signingOut}
      formError={formError}
      onEmailChange={(value) => {
        setEmail(value);
        setFormError(null);
      }}
      onPasswordChange={(value) => {
        setPassword(value);
        setFormError(null);
      }}
      onTogglePassword={() => setShowPassword((value) => !value)}
      onSubmit={(event) => void handleSignIn(event)}
    />
  );
}
