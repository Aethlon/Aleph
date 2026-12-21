import { useId, useState } from 'react';
import { motion } from 'framer-motion';
import ReasoningHeader, { type ReasoningStatus } from './ReasoningHeader';
import ReasoningBody from './ReasoningBody';
import { reasoningFrom } from './trace';
import '../agent-ui-controls.css';

/**
 * ReasoningCollapse — header + body disclosure for one reasoning trace.
 *
 * Controlled (`open` + `onOpenChange`) or uncontrolled (`defaultOpen`). The
 * body stays mounted so `aria-controls` always resolves; when collapsed it is
 * `inert` and hidden from assistive tech. Nothing renders without supplied
 * reasoning text.
 */
export interface ReasoningCollapseProps {
  text?: string | null;
  title?: string;
  status?: ReasoningStatus;
  durationMs?: number | null;
  tokenCount?: number | null;
  level?: string | null;
  defaultOpen?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  maxHeight?: number;
  id?: string;
  className?: string;
}

export default function ReasoningCollapse({
  text,
  title,
  status,
  durationMs,
  tokenCount,
  level,
  defaultOpen = false,
  open,
  onOpenChange,
  maxHeight,
  id,
  className,
}: ReasoningCollapseProps) {
  const generatedId = useId();
  const bodyId = `${id ?? generatedId}-reasoning`;
  const [internalOpen, setInternalOpen] = useState(defaultOpen);
  const controlled = open !== undefined;
  const expanded = controlled ? open : internalOpen;
  const trace = reasoningFrom({ reasoning: text });

  if (!trace) return null;

  const toggle = () => {
    const next = !expanded;
    if (!controlled) setInternalOpen(next);
    onOpenChange?.(next);
  };

  return (
    <div className={`haru-au${className ? ` ${className}` : ''}`}>
      <ReasoningHeader
        title={title}
        status={status}
        durationMs={durationMs}
        tokenCount={tokenCount}
        level={level}
        expanded={expanded}
        onToggle={toggle}
        controlsId={bodyId}
      />
      <motion.div
        id={bodyId}
        initial={false}
        animate={{ height: expanded ? 'auto' : 0, opacity: expanded ? 1 : 0 }}
        transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
        style={{ overflow: 'hidden' }}
        aria-hidden={!expanded}
        inert={!expanded}
      >
        <ReasoningBody text={trace.text} maxHeight={maxHeight} />
      </motion.div>
    </div>
  );
}
