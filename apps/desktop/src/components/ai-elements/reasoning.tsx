import { useEffect, useRef, useState } from 'react';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceLine,
} from '../../packages/ui/primitives/trace';
import { GenUiFenceText } from '../../packages/markdown/GenUiFences';

/**
 * Reasoning — the model's thinking as one quiet transcript line.
 *
 * It reads `Thinking 4s` while the model works and settles to `Thought 4s`.
 * Opening the line shows the reasoning itself. No icon and no card: the
 * transcript should look like an agent shell, where thinking is a line between
 * tool calls rather than a separate widget.
 */
export function Reasoning({
  text,
  running = false,
  durationSec,
}: {
  text: string;
  running?: boolean;
  durationSec?: number;
}) {
  const [open, setOpen] = useState<boolean>();
  const startRef = useRef<number | null>(running ? Date.now() : null);
  const [elapsed, setElapsed] = useState(0);

  useEffect(() => {
    if (!running) {
      if (startRef.current !== null) {
        setElapsed(Math.max(1, Math.round((Date.now() - startRef.current) / 1000)));
        startRef.current = null;
      }
      return;
    }
    if (startRef.current === null) startRef.current = Date.now();
    const tick = () => {
      const started = startRef.current;
      if (started === null) return;
      setElapsed(Math.max(1, Math.round((Date.now() - started) / 1000)));
    };
    tick();
    const id = window.setInterval(tick, 500);
    return () => window.clearInterval(id);
  }, [running]);

  const seconds = durationSec ?? (elapsed > 0 ? elapsed : undefined);
  const label = running ? 'Thinking' : 'Thought';

  const line = (
    <TraceLine status={running ? 'running' : undefined} className="haru-thought-line">
      <span className={`haru-thought-verb${running ? ' haru-shimmer' : ''}`}>{label}</span>
      {seconds !== undefined && <span className="haru-thought-time">{seconds}s</span>}
    </TraceLine>
  );

  if (!text.trim()) {
    return <Trace className="haru-reasoning">{line}</Trace>;
  }

  return (
    <Trace className="haru-reasoning">
      <TraceCollapsible open={open ?? false} onOpenChange={setOpen}>
        <TraceCollapsibleTrigger className="haru-thought-trigger">{line}</TraceCollapsibleTrigger>
        {/* Reasoning stays plain prose; only a closed `haru-ui` fence inside it
            is promoted to the normal widget instead of showing raw JSON. */}
        <TraceCollapsibleContent className="haru-reasoning-text">
          <GenUiFenceText text={text} />
        </TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  );
}
