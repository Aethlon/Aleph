import { Component, type ErrorInfo, type ReactNode } from 'react';

export interface RenderBoundaryProps {
  children: ReactNode;
  /** Rendered instead of the subtree that failed. */
  fallback: ReactNode;
  /**
   * Changing this value retries the subtree. Streaming reuses the same tree
   * position for new content, so a boundary keyed only by index would stay
   * failed after a bad partial payload became valid.
   */
  resetKey?: unknown;
}

interface RenderBoundaryState {
  failed: boolean;
  resetKey: unknown;
}

/**
 * A local failure net for one markdown widget. A malformed fence must never
 * blank the whole message, so each block renders inside its own boundary.
 */
export class RenderBoundary extends Component<RenderBoundaryProps, RenderBoundaryState> {
  state: RenderBoundaryState = { failed: false, resetKey: this.props.resetKey };

  static getDerivedStateFromError(): Partial<RenderBoundaryState> {
    return { failed: true };
  }

  static getDerivedStateFromProps(
    props: RenderBoundaryProps,
    state: RenderBoundaryState,
  ): Partial<RenderBoundaryState> | null {
    if (props.resetKey !== state.resetKey) {
      return { failed: false, resetKey: props.resetKey };
    }
    return null;
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.warn('[markdown] block failed to render', error, info.componentStack);
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}
