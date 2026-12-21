import * as React from 'react';
import { type CSSProperties, type ErrorInfo, type ReactNode } from 'react';
import { ErrorState } from './ErrorState';

export interface ErrorBoundaryProps {
  children: ReactNode;
  /** Custom fallback. Receives the error and a reset callback. */
  fallback?: (error: Error, reset: () => void) => ReactNode;
  onError?: (error: Error, info: ErrorInfo) => void;
  style?: CSSProperties;
}

interface ErrorBoundaryState {
  error: Error | null;
}

/**
 * React error boundary with the canonical ErrorState fallback. It is a class
 * because `componentDidCatch` has no hooks equivalent.
 */
export class ErrorBoundary extends React.Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    this.props.onError?.(error, info);
  }

  private reset = () => this.setState({ error: null });

  render(): ReactNode {
    const { error } = this.state;
    if (!error) return this.props.children;
    if (this.props.fallback) return this.props.fallback(error, this.reset);
    return (
      <div style={this.props.style}>
        <ErrorState
          title="This section could not render."
          description={error.message}
          action={
            <button
              type="button"
              onClick={this.reset}
              style={{
                padding: '4px 10px',
                borderRadius: 'var(--radius-button)',
                background: 'var(--bg-hover)',
                color: 'var(--text-main)',
                fontFamily: 'var(--font-sans)',
                fontSize: 'var(--font-2xs)',
                cursor: 'pointer',
              }}
            >
              Try again
            </button>
          }
        />
      </div>
    );
  }
}
