import * as React from "react";
import { PhosphorIcon } from './PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
} from '@phosphor-icons/react';
import { Collapsible, CollapsibleTrigger, CollapsibleContent } from "./ui/collapsible";
import { motion, AnimatePresence } from "framer-motion";
import { ShimmerLine } from "./agentic/Shimmer";

interface ReasoningBlockProps {
  content: string;
  isThinking: boolean;
  durationMs?: number;
}

// ── Single thought line with fade-in ────────────────────────────────────────

function ThoughtLine({ text, index }: { text: string; index: number }) {
  return (
    <motion.div
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.22, ease: 'easeOut', delay: index * 0.03 }}
      style={{
        fontSize: 'var(--font-2xs)',
        color: 'var(--text-dim)',
        fontStyle: 'italic',
        lineHeight: 1.55,
        whiteSpace: 'pre-wrap',
        wordBreak: 'break-word',
        letterSpacing: '0.005em',
      }}
    >
      {text}
    </motion.div>
  );
}

// ── Main component ───────────────────────────────────────────────────────────

export function CollapsibleReasoning({ content, isThinking, durationMs }: ReasoningBlockProps) {
  const [open, setOpen] = React.useState(isThinking);
  const [seconds, setSeconds] = React.useState(0);
  const [visibleLines, setVisibleLines] = React.useState<string[]>([]);
  const prevContent = React.useRef('');

  React.useEffect(() => {
    if (isThinking) setOpen(true);
  }, [isThinking]);

  React.useEffect(() => {
    if (!isThinking) return;
    const interval = setInterval(() => setSeconds((s) => s + 1), 1000);
    return () => clearInterval(interval);
  }, [isThinking]);

  React.useEffect(() => {
    if (!isThinking) {
      setVisibleLines(content ? content.split('\n').filter(l => l.trim()) : []);
      return;
    }
    if (content !== prevContent.current) {
      prevContent.current = content;
      setVisibleLines(content ? content.split('\n').filter(l => l.trim()) : []);
    }
  }, [content, isThinking]);

  const durationStr = React.useMemo(() => {
    if (isThinking) return `${seconds}s`;
    if (durationMs !== undefined) return `${(durationMs / 1000).toFixed(1)}s`;
    const estimatedSecs = Math.max(1, Math.min(15, Math.ceil((content?.length || 0) / 140)));
    return `${estimatedSecs}s`;
  }, [isThinking, seconds, durationMs, content]);

  // ── Thinking (live) state ──────────────────────────────────────────────────

  if (isThinking) {
    return (
      <motion.div
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        style={{
          margin: '2px 0 12px',
          padding: '6px 0',
        }}
      >
        {/* Shimmer + label row */}
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginBottom: visibleLines.length > 0 ? 7 : 0 }}>
          <ShimmerLine width={58} height={6} style={{ opacity: 0.7 }} />
          <span style={{
            fontSize: 'var(--font-2xs)',
            fontFamily: 'var(--font-mono, monospace)',
            color: 'var(--accent-purple)',
            letterSpacing: '0.06em',
            textTransform: 'uppercase',
            opacity: 0.65,
          }}>
            thinking
          </span>
          <span style={{
            marginLeft: 'auto',
            fontSize: 'var(--font-3xs)',
            fontFamily: 'var(--font-mono, monospace)',
            color: 'var(--text-dim)',
            opacity: 0.7,
          }}>
            {durationStr}
          </span>
        </div>
        {visibleLines.length === 0 ? (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 6 }}>
            <ShimmerLine width="78%" height={8} style={{ opacity: 0.55 }} />
            <ShimmerLine width="56%" height={8} style={{ opacity: 0.4 }} />
          </div>
        ) : (
          <AnimatePresence mode="popLayout">
            {visibleLines.slice(-5).map((line, i) => (
              <ThoughtLine key={`${i}-${line.slice(0, 16)}`} text={line} index={i} />
            ))}
          </AnimatePresence>
        )}
      </motion.div>
    );
  }

  // ── Collapsed state ────────────────────────────────────────────────────────

  if (!content?.trim()) return null;

  const totalLines = content.split('\n').filter(l => l.trim()).length;

  return (
    <Collapsible open={open} onOpenChange={setOpen} style={{ margin: '4px 0 8px' }}>
      <CollapsibleTrigger asChild>
        <button
          style={{
            display: 'flex', alignItems: 'center', gap: 7,
            background: 'transparent',
            border: 'none',
            padding: '2px 0',
            cursor: 'pointer',
            outline: 'none',
            width: 'fit-content',
            opacity: open ? 1 : 0.65,
            transition: 'opacity 0.15s',
          }}
          onMouseEnter={e => { e.currentTarget.style.opacity = '1'; }}
          onMouseLeave={e => { e.currentTarget.style.opacity = open ? '1' : '0.65'; }}
        >
          <span style={{
            display: 'flex',
            transform: open ? 'rotate(90deg)' : 'rotate(0deg)',
            transition: 'transform 0.18s ease',
            color: 'var(--text-faint)',
          }}>
            <PhosphorIcon icon={ArrowRight01Icon} size={9} strokeWidth={2} color="currentColor" />
          </span>

          {/* Three orbs */}
          <span style={{ display: 'flex', alignItems: 'center', gap: 3 }}>
            {[0, 1, 2].map((i) => (
              <span key={i} style={{
                display: 'inline-block',
                width: 4, height: 4, borderRadius: '50%',
                background: open ? 'var(--accent-purple)' : 'color-mix(in srgb, var(--accent-purple) 50%, transparent)',
                opacity: 1 - i * 0.25,
                flexShrink: 0,
              }} />
            ))}
          </span>

          <span style={{
            fontSize: 'var(--font-2xs)',
            fontFamily: 'var(--font-mono, monospace)',
            color: open ? 'var(--accent-purple)' : 'var(--text-dim)',
            letterSpacing: '0.06em',
            textTransform: 'uppercase',
          }}>
            thought
          </span>

          <span style={{
            fontSize: 'var(--font-3xs)',
            color: 'var(--text-dim)',
            fontFamily: 'var(--font-mono, monospace)',
            opacity: 0.7,
          }}>
            {durationStr}
          </span>

          {!open && totalLines > 0 && (
            <span style={{
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-faint)',
              fontFamily: 'var(--font-mono, monospace)',
            }}>
              · {totalLines}L
            </span>
          )}
        </button>
      </CollapsibleTrigger>

      <CollapsibleContent>
        <div
          style={{
            marginTop: 6,
            paddingLeft: 13,
            borderLeft: '1.5px solid color-mix(in srgb, var(--accent-purple) 10%, transparent)',
            display: 'flex', flexDirection: 'column', gap: 1,
            marginBottom: 4,
          }}
        >
          {content.split('\n').map((line, i) => (
            line.trim() ? (
              <p key={i} style={{
                margin: '1px 0',
                fontSize: 'var(--font-xs)',
                lineHeight: 1.62,
                color: 'var(--text-dim)',
                fontStyle: 'italic',
                whiteSpace: 'pre-wrap',
                wordBreak: 'break-word',
                fontWeight: 300,
              }}>
                {line}
              </p>
            ) : (
              <div key={i} style={{ height: 3 }} />
            )
          ))}
        </div>
      </CollapsibleContent>
    </Collapsible>
  );
}
