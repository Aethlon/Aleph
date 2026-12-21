// Per-pane error boundary for editor surfaces. One crashing file must never
// blank the whole workbench stage - each MonacoEditor instance in
// SlidePanelViewer is wrapped so a render/runtime error degrades to a compact
// fallback card confined to that pane's slot.
import { Component, type ErrorInfo, type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import { logError } from '../../lib/crashRecovery';
import { APP_VERSION } from '../../lib/version';

interface EditorErrorBoundaryProps {
  children: ReactNode;
  /** Human-readable label for the fallback card (usually the file name). */
  label?: string;
}

interface EditorErrorBoundaryState {
  error: Error | null;
}

class EditorErrorBoundary extends Component<EditorErrorBoundaryProps, EditorErrorBoundaryState> {
  state: EditorErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): EditorErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // Route through crashRecovery so pane crashes reach the diagnostics ring.
    logError({
      error_message: error.message,
      stack_trace: error.stack || info.componentStack || '',
      component: 'EditorErrorBoundary',
      severity: 'error',
      session_state: null,
      platform: navigator.platform,
      app_version: APP_VERSION,
      timestamp: Date.now(),
    });
  }

  handleRetry = () => {
    // Clearing the error re-renders (and effectively remounts) the failed
    // subtree. If the crash is deterministic the boundary simply re-catches.
    this.setState({ error: null });
  };

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div style={{ flex: 1, minHeight: 0, display: 'flex', alignItems: 'center', justifyContent: 'center', padding: 20 }}>
        <div
          style={{
            maxWidth: 360, width: '100%', display: 'flex', flexDirection: 'column', gap: 8,
            padding: 14, borderRadius: 'var(--radius-input)',
            border: '1px solid color-mix(in srgb, var(--error) 28%, transparent)',
            background: 'color-mix(in srgb, var(--error) 7%, var(--bg-surface))',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <PhosphorIcon icon={AlertCircleIcon} size={15} strokeWidth={1.5} color="var(--error)" style={{ flexShrink: 0 }} />
            <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>
              Editor crashed{this.props.label ? ` — ${this.props.label}` : ''}
            </span>
          </div>
          <code
            style={{
              fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)',
              wordBreak: 'break-word', lineHeight: 1.5,
            }}
          >
            {error.message.slice(0, 240)}
          </code>
          <button
            onClick={this.handleRetry}
            style={{
              alignSelf: 'flex-start', padding: '6px 12px', fontSize: 'var(--font-xs)', fontWeight: 500,
              borderRadius: 'var(--radius-sm)', border: 'none', cursor: 'pointer',
              background: 'var(--accent)', color: 'var(--accent-fg)', transition: 'opacity 0.15s',
            }}
            onMouseEnter={(e) => (e.currentTarget.style.opacity = '0.85')}
            onMouseLeave={(e) => (e.currentTarget.style.opacity = '1')}
          >
            Retry
          </button>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
            If it keeps crashing, close this tab and reopen the file.
          </span>
        </div>
      </div>
    );
  }
}

export default EditorErrorBoundary;
