import * as React from 'react';
import { globalEventBus } from '../../lib/agent/stream/event-bus';

export interface LiveEvent {
  id: string;
  topic: string;
  /** Raw bus payload; the shape differs per topic, so consumers narrow it. */
  payload: unknown;
  ts: number;
}

const FEED_TOPICS = [
  'agent-stream:text_delta',
  'agent-stream:reasoning_delta',
  'agent-stream:tool_call_start',
  'agent-stream:tool_call_end',
  'agent-stream:file_changed',
  'agent-stream:step_finish',
  'agent-stream:finish',
  'agent-stream:error',
  'agent-stream:phase_entered',
  'agent-stream:memory_updated',
  'agent-stream:intent',
  'agent-stream:plan_pending',
  'agent-stream:subagent_progress',
  'agent-stream:sub_agent_progress',
];

const FEED_CAP = 250;

export function useTimelineFeed(active: boolean): LiveEvent[] {
  const [events, setEvents] = React.useState<LiveEvent[]>([]);
  const counter = React.useRef(0);

  React.useEffect(() => {
    if (!active) return;
    counter.current = 0;
    setEvents([]);
    const unsubs = FEED_TOPICS.map((topic) =>
      globalEventBus.on(topic, (payload) => {
        counter.current += 1;
        const ev: LiveEvent = {
          id: `${topic}:${counter.current}:${Date.now()}`,
          topic,
          payload,
          ts: Date.now(),
        };
        setEvents((prev) =>
          prev.length >= FEED_CAP
            ? [...prev.slice(prev.length - FEED_CAP + 1), ev]
            : [...prev, ev],
        );
      }),
    );
    return () => {
      for (const unsub of unsubs) unsub();
    };
  }, [active]);

  return events;
}
