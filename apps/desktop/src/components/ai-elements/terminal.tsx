import { useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  TerminalIcon,
} from '@phosphor-icons/react';
import { Loader } from '../../packages/motion';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceDescription,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from '../../packages/ui/primitives/trace';

export type TerminalStatus = 'running' | 'ok' | 'error';

export function TerminalLine({
  command,
  output = '',
  status = 'ok',
  durationMs,
}: {
  command: string;
  output?: string;
  status?: TerminalStatus;
  durationMs?: number;
}) {
  const [open, setOpen] = useState<boolean>();
  const hasOutput = output.trim().length > 0;

  const title =
    status === 'running'
      ? `Running ${command}`
      : status === 'error'
        ? `${command} failed`
        : `Ran ${command}`;

  const line = (
    <TraceLine status={status === 'running' ? 'running' : status === 'error' ? 'error' : undefined}>
      <TraceIcon>
        {status === 'running' ? (
          <Loader variant="dots" size={3} gap={2} tone="accent" />
        ) : status === 'error' ? (
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
        ) : (
          <PhosphorIcon icon={CheckmarkCircle02Icon} size={13} strokeWidth={1.8} color="currentColor" />
        )}
      </TraceIcon>
      <TraceIcon>
        <PhosphorIcon icon={TerminalIcon} size={13} strokeWidth={1.7} color="currentColor" />
      </TraceIcon>
      <TraceTitle>
        <span className="haru-terminal-command" title={title}>
          {command}
        </span>
      </TraceTitle>
      {typeof durationMs === 'number' && durationMs > 0 && (
        <TraceDescription>{formatDuration(durationMs)}</TraceDescription>
      )}
    </TraceLine>
  );

  if (!hasOutput) {
    return <Trace className="haru-terminal">{line}</Trace>;
  }

  return (
    <Trace className="haru-terminal">
      <TraceCollapsible open={open ?? (status === 'running')} onOpenChange={setOpen}>
        <TraceCollapsibleTrigger>{line}</TraceCollapsibleTrigger>
        <TraceCollapsibleContent>
          <pre className="haru-terminal-output">{output}</pre>
        </TraceCollapsibleContent>
      </TraceCollapsible>
    </Trace>
  );
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)}s`;
}
