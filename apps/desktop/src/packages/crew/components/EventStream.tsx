/**
 * Live event pane for one agent.
 *
 * Renders the events forwarded by the Rust SSE bridge and an honest
 * connection line: the dot's tone is the stream state, and the empty message
 * says whether we are waiting, unavailable, or simply have nothing yet.
 */

import { useEffect, useRef } from 'react';
import { EraserIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import type { CrewError, CrewEvent } from '../types';
import { ClockLabel } from './FieldList';

export type StreamState = 'idle' | 'connecting' | 'open' | 'error' | 'closed';

const STATE_LABEL: Record<StreamState, string> = {
  idle: 'Idle',
  connecting: 'Connecting',
  open: 'Live',
  error: 'Unavailable',
  closed: 'Closed',
};

const STATE_TONE: Record<StreamState, string> = {
  idle: 'neutral',
  connecting: 'warning',
  open: 'live',
  error: 'failed',
  closed: 'idle',
};

function emptyMessage(state: StreamState, error: CrewError | null): string {
  if (state === 'error') return error?.message ?? 'The event stream is unavailable.';
  if (state === 'connecting') return 'Connecting to the event stream…';
  if (state === 'closed') return 'The stream closed. Reopen the agent to reconnect.';
  if (state === 'idle') return 'Select an agent to follow its events.';
  return 'Waiting for events…';
}

export function EventStream({
  events,
  state,
  error,
  onClear,
}: {
  events: readonly CrewEvent[];
  state: StreamState;
  error: CrewError | null;
  onClear: () => void;
}) {
  const logRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const element = logRef.current;
    if (element) element.scrollTop = element.scrollHeight;
  }, [events.length]);

  return (
    <div className="crew-events">
      <div className="crew-events-head">
        <span className="crew-status" data-tone={STATE_TONE[state]}>
          <span className="crew-status-dot" aria-hidden="true" />
          {STATE_LABEL[state]}
        </span>
        <span className="crew-row-spacer" />
        <span className="crew-hint">{events.length} event{events.length === 1 ? '' : 's'}</span>
        <button
          type="button"
          className="crew-icon-btn"
          aria-label="Clear events"
          title="Clear events"
          disabled={events.length === 0}
          onClick={onClear}
        >
          <PhosphorIcon icon={EraserIcon} size={12} strokeWidth={1.7} color="currentColor" />
        </button>
      </div>
      <div
        ref={logRef}
        className="crew-log"
        role="log"
        aria-live="polite"
        aria-label="Agent events"
      >
        {events.length === 0 ? (
          <p className="crew-log-empty">
            {state === 'error' ? (
              <PhosphorIcon icon={WarningCircleIcon} size={12} strokeWidth={1.7} color="currentColor" />
            ) : null}
            {emptyMessage(state, error)}
          </p>
        ) : (
          events.map((event, index) => (
            <div className="crew-log-row" key={`${event.at_ms}-${event.seq ?? index}`}>
              <ClockLabel atMs={event.at_ms} />
              <span className="crew-log-kind">{event.kind || 'event'}</span>
              <span className="crew-log-message">{event.message || '—'}</span>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
