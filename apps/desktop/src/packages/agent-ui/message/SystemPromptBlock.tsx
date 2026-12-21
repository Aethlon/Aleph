import { useEffect, useId, useRef, useState } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import { CaretRightIcon, CheckIcon, CopyIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { copyText } from '../../markdown/copy';
import './system-prompt-block.css';

const EASE_SNAPPY: [number, number, number, number] = [0.16, 1, 0.3, 1];

/** Same rough ratio the harness uses for its own context estimates. */
export function estimatePromptTokens(text: string): number {
  return Math.ceil(text.trim().length / 4);
}

const PROMPT_HEADING =
  /^\s*(?:#+\s|\/\/\s|<\w+>|you are\b|your (?:role|task|job)\b|role:|instructions?:|guidelines:|rules:)/im;

/**
 * Whether a persisted system message is a prompt rather than a runtime notice.
 *
 * An explicit title wins. Otherwise the text has to be long, multi-line and
 * shaped like instructions - a short "Finished 1 shell" notice must stay a
 * one-line notice, never a prompt block.
 */
export function looksLikeSystemPrompt(title: string | undefined, text: string | undefined): boolean {
  if (/system[\s_-]?prompt|system[\s_-]?message/i.test(title ?? '')) return true;
  const body = (text ?? '').trim();
  if (body.length < 600) return false;
  const lines = body.split(/\r?\n/).filter((line) => line.trim()).length;
  if (lines < 8) return false;
  return PROMPT_HEADING.test(body);
}

export interface SystemPromptBlockProps {
  text: string;
  title?: string;
  defaultOpen?: boolean;
  className?: string;
}

/**
 * A system prompt as a proper collapsible block: a quiet header with the
 * character/token count and a copy action, and a soft-wrapped monospace body
 * in a bounded scroll region. Used anywhere the ADE has to show a prompt
 * verbatim instead of dumping it as a bare paragraph.
 */
export default function SystemPromptBlock({
  text,
  title = 'System prompt',
  defaultOpen = false,
  className,
}: SystemPromptBlockProps) {
  const [open, setOpen] = useState(defaultOpen);
  const [copyState, setCopyState] = useState<'idle' | 'copied' | 'failed'>('idle');
  const bodyId = useId();
  const reducedMotion = useReducedMotion();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  useEffect(() => {
    if (copyState === 'idle') return;
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopyState('idle'), 1800);
  }, [copyState]);

  const chars = text.length;
  const tokens = estimatePromptTokens(text);
  const copyLabel = copyState === 'copied' ? 'Copied' : copyState === 'failed' ? 'Copy failed' : 'Copy';
  const copyIcon = copyState === 'copied' ? CheckIcon : copyState === 'failed' ? WarningCircleIcon : CopyIcon;

  return (
    <section className={`haru-system-prompt${className ? ` ${className}` : ''}`} aria-label={title}>
      <div className="haru-system-prompt-head">
        <button
          type="button"
          className="haru-system-prompt-toggle"
          aria-expanded={open}
          aria-controls={bodyId}
          onClick={() => setOpen((value) => !value)}
        >
          <PhosphorIcon
            icon={CaretRightIcon}
            size={10}
            strokeWidth={2.2}
            color="currentColor"
            className="haru-system-prompt-caret"
          />
          <span className="haru-system-prompt-title">{title}</span>
          <span className="haru-system-prompt-count">
            {chars.toLocaleString()} chars · ~{tokens.toLocaleString()} tokens
          </span>
        </button>
        <button
          type="button"
          className="haru-system-prompt-copy"
          title="Copy system prompt"
          aria-label="Copy system prompt"
          disabled={chars === 0}
          onClick={() => {
            void copyText(text).then((ok) => setCopyState(ok ? 'copied' : 'failed'));
          }}
        >
          <PhosphorIcon
            icon={copyIcon}
            size={12}
            strokeWidth={1.8}
            color={
              copyState === 'copied'
                ? 'var(--success)'
                : copyState === 'failed'
                  ? 'var(--error)'
                  : 'currentColor'
            }
          />
          <span>{copyLabel}</span>
          <span className="haru-system-prompt-sr" role="status" aria-live="polite">
            {copyState === 'copied' ? 'System prompt copied' : copyState === 'failed' ? 'Copy failed' : ''}
          </span>
        </button>
      </div>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            key="body"
            id={bodyId}
            className="haru-system-prompt-body"
            initial={{ height: 0, opacity: 0 }}
            animate={{ height: 'auto', opacity: 1 }}
            exit={{ height: 0, opacity: 0 }}
            transition={{ duration: reducedMotion ? 0 : 0.18, ease: EASE_SNAPPY }}
          >
            <pre className="haru-system-prompt-text">{text}</pre>
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
}
