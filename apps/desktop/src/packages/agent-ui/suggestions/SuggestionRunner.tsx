import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowRightIcon,
  CheckCircleIcon,
  LightningIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import '../agent-ui-controls.css';

/**
 * SuggestionRunner — runs one suggested prompt and reports the real outcome.
 *
 * The host injects the actual work through `onRun`, so this control never
 * touches a backend on its own. States are idle / running / completed / error /
 * cancelled; a result is shown only when `onRun` returned text, and an abort
 * reads as cancelled, never failed.
 */
export interface Suggestion {
  id?: string;
  label: string;
  prompt: string;
}

export type SuggestionRunnerState = 'idle' | 'running' | 'completed' | 'error' | 'cancelled';

export interface SuggestionRunOptions {
  signal: AbortSignal;
}

export interface SuggestionRunnerProps {
  suggestion: Suggestion;
  onRun?: (suggestion: Suggestion, options: SuggestionRunOptions) => Promise<string | void> | string | void;
  onResult?: (result: string, suggestion: Suggestion) => void;
  onError?: (error: string, suggestion: Suggestion) => void;
  onDismiss?: () => void;
  disabled?: boolean;
  autoRun?: boolean;
  className?: string;
}

function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error ?? 'unknown error');
}

export default function SuggestionRunner({
  suggestion,
  onRun,
  onResult,
  onError,
  onDismiss,
  disabled = false,
  autoRun = false,
  className,
}: SuggestionRunnerProps) {
  const [state, setState] = useState<SuggestionRunnerState>('idle');
  const [result, setResult] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const controllerRef = useRef<AbortController | null>(null);
  const runningRef = useRef(false);
  const autoKey = useRef<string | null>(null);

  useEffect(
    () => () => {
      controllerRef.current?.abort();
    },
    [],
  );

  const run = useCallback(async () => {
    if (!onRun || disabled || runningRef.current) return;
    runningRef.current = true;
    const controller = new AbortController();
    controllerRef.current = controller;
    setState('running');
    setError(null);
    setResult(null);
    try {
      const output = await onRun(suggestion, { signal: controller.signal });
      if (controller.signal.aborted) {
        setState('cancelled');
        return;
      }
      const text = typeof output === 'string' ? output : '';
      setResult(text.length > 0 ? text : null);
      setState('completed');
      if (text.length > 0) onResult?.(text, suggestion);
    } catch (caught) {
      if (controller.signal.aborted) {
        setState('cancelled');
        return;
      }
      const message = messageOf(caught);
      setError(message);
      setState('error');
      onError?.(message, suggestion);
    } finally {
      runningRef.current = false;
      if (controllerRef.current === controller) controllerRef.current = null;
    }
  }, [disabled, onError, onResult, onRun, suggestion]);

  const stop = () => {
    controllerRef.current?.abort();
    controllerRef.current = null;
    runningRef.current = false;
    setState('cancelled');
  };

  useEffect(() => {
    const key = suggestion.id ?? suggestion.prompt;
    if (!autoRun || disabled || !onRun) return;
    if (autoKey.current === key) return;
    autoKey.current = key;
    void run();
  }, [autoRun, disabled, onRun, run, suggestion.id, suggestion.prompt]);

  const running = state === 'running';
  const stateLabel =
    state === 'running'
      ? 'running'
      : state === 'completed'
        ? 'done'
        : state === 'error'
          ? 'failed'
          : state === 'cancelled'
            ? 'cancelled'
            : null;

  return (
    <div
      className={`haru-au haru-au-suggestion${className ? ` ${className}` : ''}`}
      role="group"
      aria-label={`Suggestion: ${suggestion.label}`}
      aria-busy={running || undefined}
    >
      <div className="haru-au-suggestion-head">
        <span style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--accent)' }} aria-hidden="true">
          <PhosphorIcon icon={LightningIcon} size={12} strokeWidth={1.8} color="currentColor" />
        </span>
        <span className="haru-au-suggestion-label">{suggestion.label}</span>
        <span className="haru-au-suggestion-prompt" title={suggestion.prompt}>
          {suggestion.prompt}
        </span>
        <span className="haru-au-spacer" />

        {stateLabel ? (
          <span className="haru-au-meter-value" data-state={state}>
            {stateLabel}
          </span>
        ) : null}

        {running ? (
          <>
            <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
            <button type="button" className="haru-au-btn haru-au-btn--sm" onClick={stop}>
              Stop
            </button>
          </>
        ) : (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            data-variant={state === 'error' ? 'solid' : undefined}
            onClick={() => void run()}
            disabled={disabled || !onRun}
            title={!onRun ? 'No runner connected' : undefined}
            aria-label={`${state === 'error' ? 'Retry' : 'Run'} suggestion: ${suggestion.label}`}
          >
            {state === 'error' ? 'Retry' : state === 'cancelled' ? 'Run again' : 'Run'}
            <PhosphorIcon icon={ArrowRightIcon} size={10} strokeWidth={2} color="currentColor" />
          </button>
        )}

        {onDismiss ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
            aria-label={`Dismiss suggestion: ${suggestion.label}`}
            title="Dismiss"
            onClick={onDismiss}
          >
            <PhosphorIcon icon={XIcon} size={10} strokeWidth={2} color="currentColor" />
          </button>
        ) : null}
      </div>

      {state === 'completed' && result === null ? (
        <div className="haru-au-inline" role="status" style={{ color: 'var(--success)', fontSize: 'var(--font-3xs)' }}>
          <PhosphorIcon icon={CheckCircleIcon} size={11} strokeWidth={1.9} color="currentColor" />
          <span>Finished.</span>
        </div>
      ) : null}

      {result !== null ? (
        <div className="haru-au-suggestion-result" role="status" aria-live="polite">
          {result}
        </div>
      ) : null}

      {error ? (
        <div className="haru-au-note" data-tone="error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={12} strokeWidth={1.8} color="currentColor" />
          <span className="haru-au-note-body">{error}</span>
        </div>
      ) : null}
    </div>
  );
}
