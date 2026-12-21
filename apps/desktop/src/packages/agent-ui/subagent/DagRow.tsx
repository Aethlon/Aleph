import { TreeStructureIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { normalizeExecutionStatus } from '../tool-call/events';
import { ExecutionStatusIcon, ExecutionStatusLabel } from '../shared/StatusIcon';
import { formatDuration } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * DagRow — one task in a pipeline DAG.
 *
 * A selectable row (a real button when `onSelect` is given) that shows the
 * task's lifecycle as text plus icon, its own summary and only the metadata the
 * caller actually has. `depth` indents nested stages without drawing a tree of
 * borders.
 */
export interface DagRowProps {
  id?: string;
  label: string;
  status?: string | null;
  detail?: string | null;
  /** Pre-formatted metadata such as "3 turns · 2 files". */
  meta?: string | null;
  durationMs?: number | null;
  depth?: number;
  selected?: boolean;
  onSelect?: () => void;
  className?: string;
}

export default function DagRow({
  id,
  label,
  status,
  detail,
  meta,
  durationMs,
  depth = 0,
  selected = false,
  onSelect,
  className,
}: DagRowProps) {
  const normalized = normalizeExecutionStatus(status);
  const duration = formatDuration(durationMs);

  const content = (
    <>
      <span style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }} aria-hidden="true">
        <PhosphorIcon icon={TreeStructureIcon} size={12} strokeWidth={1.7} color="currentColor" />
      </span>
      <ExecutionStatusIcon status={normalized} />
      <span
        className="haru-au-truncate"
        style={{ color: selected ? 'var(--text-main)' : 'var(--text-muted)', fontSize: 'var(--font-2xs)', fontWeight: selected ? 500 : 400 }}
      >
        {label}
      </span>
      {detail ? <span className="haru-au-tool-summary">{detail}</span> : null}
      <span className="haru-au-spacer" />
      <ExecutionStatusLabel status={normalized} />
      {meta ? <span className="haru-au-meter-value">{meta}</span> : null}
      {duration ? <span className="haru-au-meter-value">{duration}</span> : null}
    </>
  );

  if (!onSelect) {
    return (
      <div
        id={id}
        className={`haru-au-row${className ? ` ${className}` : ''}`}
        style={{ paddingLeft: 8 + depth * 14 }}
        data-selected={selected || undefined}
      >
        {content}
      </div>
    );
  }

  return (
    <button
      id={id}
      type="button"
      className={`haru-au-row${className ? ` ${className}` : ''}`}
      style={{ paddingLeft: 8 + depth * 14 }}
      aria-current={selected ? 'step' : undefined}
      aria-pressed={selected}
      onClick={onSelect}
    >
      {content}
    </button>
  );
}
