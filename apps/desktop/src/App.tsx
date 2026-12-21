import {
  Component,
  ReactNode,
  Suspense,
  createContext,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { MotionConfig } from "framer-motion";
import { QueryClientProvider } from '@tanstack/react-query';
import { queryClient } from "./lib/queryClient";
import { logError } from "./lib/crashRecovery";
import { APP_VERSION } from "./lib/version";
import AppShell from "./layouts/AppShell";
import ProgressDots from "./components/agentic/ProgressDots";
import "./index.css";
import "./haru.css";
import "./styles/window-chrome.css";

interface ErrorBoundaryState {
  error: string | null;
  stack: string | null;
  showStack: boolean;
}

class ErrorBoundary extends Component<
  { children: ReactNode },
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { error: null, stack: null, showStack: false };
  static getDerivedStateFromError(e: Error) {
    return { error: e.message, stack: e.stack || null };
  }
  componentDidCatch(error: Error) {
    logError({
      error_message: error.message,
      stack_trace: error.stack || '',
      component: 'App',
      severity: 'fatal',
      session_state: null,
      platform: navigator.platform,
      app_version: APP_VERSION,
      timestamp: Date.now(),
    });
  }
  clearAppData = () => {
    try { localStorage.clear(); } catch { /* ignore */ }
    this.setState({ error: null, stack: null });
  };
  render() {
    if (this.state.error) {
      return (
        <div
          role="alert"
          style={{
            position: 'fixed', inset: 0, display: 'flex', flexDirection: 'column',
            alignItems: 'center', justifyContent: 'center',
            background: 'var(--bg-deep)', color: 'var(--error)',
            fontFamily: 'var(--font-mono)',
            gap: 12, padding: 24, textAlign: 'center',
          }}
        >
          <strong style={{ fontSize: 'var(--font-lg)', letterSpacing: '-0.02em', color: 'var(--text-main)' }}>
            App crashed
          </strong>
          <code
            style={{
              fontSize: 'var(--font-xs)', color: 'var(--text-muted)', maxWidth: 600,
              wordBreak: 'break-all',
            }}
          >
            {this.state.error}
          </code>
          <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
            <button
              onClick={() => this.setState({ error: null, stack: null })}
              style={{
                padding: '8px 16px', borderRadius: 'var(--radius-button)',
                background: 'var(--error)', color: 'var(--bg-deep)', border: 'none',
                cursor: 'pointer', fontSize: 'var(--font-xs)',
              }}
            >
              Retry
            </button>
            <button
              onClick={this.clearAppData}
              style={{
                padding: '8px 16px', borderRadius: 'var(--radius-button)',
                background: 'var(--overlay-hover)', color: 'var(--text-muted)',
                border: '1px solid var(--border)', cursor: 'pointer', fontSize: 'var(--font-xs)',
              }}
            >
              Clear app data &amp; retry
            </button>
            <button
              onClick={() => this.setState(s => ({ showStack: !s.showStack }))}
              style={{
                padding: '8px 16px', borderRadius: 'var(--radius-button)',
                background: 'transparent', color: 'var(--text-faint)',
                border: '1px solid var(--border)', cursor: 'pointer', fontSize: 'var(--font-xs)',
              }}
            >
              {this.state.showStack ? 'Hide details' : 'Show details'}
            </button>
          </div>
          {this.state.showStack && this.state.stack && (
            <pre style={{
              marginTop: 8, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', maxWidth: 640,
              maxHeight: 200, overflow: 'auto', textAlign: 'left',
              padding: 12, borderRadius: 'var(--radius-sm)',
              background: 'var(--bg-surface)', border: '1px solid var(--border)',
              wordBreak: 'break-all', whiteSpace: 'pre-wrap',
            }}>
              {this.state.stack}
            </pre>
          )}
        </div>
      );
    }
    return this.props.children;
  }
}

const BusyContext = createContext(false);

/**
 * `reducedMotion="user"` is the only thing that makes framer-motion honour
 * `prefers-reduced-motion` — the CSS media query in base.css cannot reach
 * framer's inline styles or WAAPI animations. Without this wrapper all 63
 * framer-motion call sites animate regardless of the OS setting.
 */
function AppInner() {
  return (
    <MotionConfig reducedMotion="user">
      <main aria-busy={useContext(BusyContext)} style={{ display: "contents" }}>
        <AppShell />
      </main>
    </MotionConfig>
  );
}

/**
 * Sits inside the Suspense boundary, so its effect only fires once the shell
 * has actually resolved - that is the signal <main> uses for aria-busy.
 */
function ReadyGate({ onReady, children }: { onReady: () => void; children: ReactNode }) {
  useEffect(() => { onReady(); }, [onReady]);
  return <>{children}</>;
}

function ShellFallback() {
  return (
    <div
      role="status"
      aria-busy="true"
      style={{
        position: "fixed",
        inset: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "var(--bg-deep)",
        color: "var(--text-dim)",
        fontFamily: "var(--font-mono)",
        fontSize: 'var(--font-2xs)',
      }}
    >
      <ProgressDots size={4} gap={4} style={{ color: "var(--accent)" }} />
    </div>
  );
}

function ShellBoundary() {
  const [busy, setBusy] = useState(true);
  const ready = useMemo(() => () => setBusy(false), []);
  return (
    <BusyContext.Provider value={busy}>
      <Suspense fallback={<ShellFallback />}>
        <ReadyGate onReady={ready}>
          <AppInner />
        </ReadyGate>
      </Suspense>
    </BusyContext.Provider>
  );
}

export default function App() {
  return (
    <QueryClientProvider client={queryClient}>
      <ErrorBoundary>
        <ShellBoundary />
      </ErrorBoundary>
    </QueryClientProvider>
  );
}
