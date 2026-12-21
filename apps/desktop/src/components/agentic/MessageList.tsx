import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Virtuoso, type VirtuosoHandle } from 'react-virtuoso';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ChatCircleDotsIcon as AiChat01Icon,
  ArrowDownIcon as ArrowDown02Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { MessageBubble } from '../message';
import { FONTS } from './constants';
import { CHAT_SUGGESTIONS } from '../../packages/agent-ui/suggestions/chatSuggestions';
import ThinkingShimmer from './Shimmer';
import { Loader } from '../../packages/motion';
import TaskSections from '../../packages/agent-ui/subagent/TaskSections';

/** Guide §5: empty state = icon + one sentence + suggested actions. Every
 *  example dispatches `haru:agent-suggestion` with `send: true` so one click
 *  runs the task instead of leaving the user with a prefilled box. */
const SUGGESTIONS = CHAT_SUGGESTIONS;

/** Space the jump pill needs below the last row. It is a constant, not a
 *  per-row value driven by the at-bottom flag: `renderRow` reads that flag
 *  through a ref (so its identity stays stable), which means a row already
 *  mounted when the pill appears can never grow to make room for it. A fixed
 *  footer after the list clears the pill for every scroll position instead. */
const THREAD_TAIL = 'var(--chat-tail)';

function runSuggestion(prompt: string) {
  window.dispatchEvent(new CustomEvent('haru:agent-suggestion', { detail: { prompt, send: true } }));
}

function dayLabel(timestamp: number): string {
  const date = new Date(timestamp);
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startOfDay = new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  const diffDays = Math.round((startOfToday - startOfDay) / 86_400_000);
  if (diffDays === 0) return 'Today';
  if (diffDays === 1) return 'Yesterday';
  const options: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' };
  if (date.getFullYear() !== now.getFullYear()) options.year = 'numeric';
  return new Intl.DateTimeFormat(undefined, options).format(date);
}

function DateDivider({ timestamp }: { timestamp: number }) {
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 12, width: '100%' }}>
      <span style={{ flex: 1, height: 1, background: 'var(--border)' }} />
      <span style={{
        fontFamily: FONTS.mono,
        fontSize: 'var(--font-3xs)',
        letterSpacing: '0.12em',
        textTransform: 'uppercase',
        color: 'var(--text-faint)',
        whiteSpace: 'nowrap',
        userSelect: 'none',
      }}>
        {dayLabel(timestamp)}
      </span>
      <span style={{ flex: 1, height: 1, background: 'var(--border)' }} />
    </div>
  );
}

function TypingDots() {
  return <ThinkingShimmer label="thinking" compact lines={1} />;
}

/** Task cards live above the thread; Virtuoso renders the header outside the
 *  virtualized range so it stays mounted while the thread scrolls. */
function ThreadHeader() {
  return <TaskSections />;
}

/** Sits after the last row inside the scroller, so the jump pill never lands on
 *  a message. Constant height: a footer that resized with the pill would change
 *  the scroll extent under the user and nudge the thread. */
function ThreadTail() {
  return <div style={{ height: THREAD_TAIL }} aria-hidden="true" />;
}

type ChatMessage = {
  id: number;
  role: 'user' | 'assistant';
  content: string;
  timestamp: number;
};

type ChatRow =
  | { kind: 'message'; msg: ChatMessage; showDivider: boolean }
  | { kind: 'typing' };

interface MessageListProps {
  liveCmdOutput?: string;
}

function EmptyState({ isRunning }: { isRunning: boolean }) {
  return (
    <div style={{
      display: 'flex',
      flexDirection: 'column',
      alignItems: 'center',
      gap: 12,
      textAlign: 'center',
      padding: '0 var(--chat-gutter)',
      width: '100%',
    }}>
      <motion.span
        initial={{ opacity: 0, scale: 0.96 }}
        animate={{ opacity: 1, scale: 1 }}
        transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          width: 32,
          height: 32,
          borderRadius: 'var(--radius-card)',
          background: 'var(--overlay-hover)',
          boxShadow: 'var(--dock-ring)',
          color: 'var(--text-muted)',
          flexShrink: 0,
        }}
      >
        <PhosphorIcon icon={AiChat01Icon} size={16} strokeWidth={1.5} color="currentColor" />
      </motion.span>

      <span style={{
        fontFamily: FONTS.sans,
        fontSize: 'var(--font-xs)',
        fontWeight: 400,
        lineHeight: 1.5,
        color: 'var(--text-muted)',
        maxWidth: 280,
      }}>
        Describe a task — Haru plans it, then makes the changes.
      </span>

      {isRunning ? (
        <div style={{ width: '100%', maxWidth: 340, display: 'flex', justifyContent: 'center' }}>
          <ThinkingShimmer label="thinking" lines={2} />
        </div>
      ) : (
        <div style={{
          display: 'grid',
          gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
          gap: 6,
          width: '100%',
          maxWidth: 360,
        }}>
          {SUGGESTIONS.map((s) => (
            <motion.button
              key={s.label}
              type="button"
              onClick={() => runSuggestion(s.prompt)}
              whileTap={{ scale: 0.985 }}
              transition={{ duration: 0.14 }}
              title={s.prompt}
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 6,
                minWidth: 0,
                padding: '7px 9px',
                borderRadius: 'var(--radius-input)',
                border: 'none',
                background: 'var(--overlay-hover)',
                cursor: 'pointer',
                fontFamily: FONTS.sans,
                fontSize: 'var(--font-xs)',
                fontWeight: 400,
                color: 'var(--text-muted)',
                textAlign: 'left',
                lineHeight: 1.35,
                transition: 'background 0.12s ease, color 0.12s ease',
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.background = 'var(--overlay-active)';
                e.currentTarget.style.color = 'var(--text-main)';
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.background = 'var(--overlay-hover)';
                e.currentTarget.style.color = 'var(--text-muted)';
              }}
            >
              <span style={{ display: 'flex', flexShrink: 0, color: 'var(--text-faint)' }}>
                <PhosphorIcon icon={s.icon} size={12} strokeWidth={1.5} color="currentColor" />
              </span>
              <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {s.label}
              </span>
            </motion.button>
          ))}
        </div>
      )}
    </div>
  );
}

function MessageList({ liveCmdOutput }: MessageListProps) {
  const pilotChatHistory = useStore((s) => s.pilotChatHistory);
  const activeTask = useStore((s) => s.activeTask);
  const pilotChatBusy = useStore((s) => s.pilotChatBusy);
  const isRunning = pilotChatBusy || activeTask?.status === 'running';
  const virtuosoRef = useRef<VirtuosoHandle>(null);
  const [atBottom, setAtBottom] = useState(true);

  // Virtuoso owns the scroll container, so a message outside the rendered
  // window has no DOM node to scrollIntoView - go through its index.
  const rowIndexById = useMemo(() => {
    const map = new Map<number, number>();
    pilotChatHistory.forEach((msg, i) => map.set(msg.id, i));
    return map;
  }, [pilotChatHistory]);

  useEffect(() => {
    const onScrollToMessage = (event: Event) => {
      const { messageId } = (event as CustomEvent).detail || {};
      if (messageId == null) return;
      const index = rowIndexById.get(messageId);
      if (index === undefined) return;
      virtuosoRef.current?.scrollToIndex({ index, align: 'start', behavior: 'smooth' });
    };
    window.addEventListener('haru:scroll-to-message', onScrollToMessage as EventListener);
    return () => window.removeEventListener('haru:scroll-to-message', onScrollToMessage as EventListener);
  }, [rowIndexById]);

  const jumpToLatest = () => {
    virtuosoRef.current?.scrollToIndex({ index: 'LAST', align: 'end', behavior: 'smooth' });
  };

  const hasMessages = pilotChatHistory.length > 0;
  const lastAssistantId = useMemo(
    () => [...pilotChatHistory].reverse().find((msg) => msg.role === 'assistant')?.id,
    [pilotChatHistory],
  );
  const lastMsg = pilotChatHistory[pilotChatHistory.length - 1];
  const showTyping = isRunning && !!lastMsg && lastMsg.role === 'assistant' && !(lastMsg.content || '').trim();

  // Streaming deltas only mutate the last message, but they still produce a
  // new history array - this memo keeps earlier rows referentially stable so
  // Virtuoso does not invalidate their item state.
  const rows = useMemo<ChatRow[]>(() => {
    const out: ChatRow[] = pilotChatHistory.map((msg, i) => {
      const prev = pilotChatHistory[i - 1];
      const showDivider = i > 0 && new Date(msg.timestamp).toDateString() !== new Date(prev.timestamp).toDateString();
      return { kind: 'message', msg: msg as ChatMessage, showDivider };
    });
    if (showTyping) out.push({ kind: 'typing' });
    return out;
  }, [pilotChatHistory, showTyping]);

  // `itemContent` identity decides whether Virtuoso re-renders every mounted
  // row, so the streaming token and the run flags are read through refs.
  // Otherwise a single delta re-renders the whole visible window.
  const liveOutputRef = useRef(liveCmdOutput);
  liveOutputRef.current = liveCmdOutput;
  const isRunningRef = useRef(isRunning);
  isRunningRef.current = isRunning;
  const lastAssistantIdRef = useRef(lastAssistantId);
  lastAssistantIdRef.current = lastAssistantId;

  const renderRow = useCallback((index: number, row: ChatRow) => {
    // The last row hands its bottom space to the list footer, so the resting
    // gap above the composer is the tail in one place instead of a per-row
    // value that has to track the pill.
    const pad = `0 var(--chat-gutter) ${index === rows.length - 1 ? '0' : 'var(--chat-gutter)'}`;
    if (row.kind === 'typing') {
      return (
        <div style={{ width: '100%', maxWidth: '48rem', margin: '0 auto', padding: pad }}>
          <TypingDots />
        </div>
      );
    }
    const { msg, showDivider } = row;
    const isStreaming = isRunningRef.current && msg.id === lastAssistantIdRef.current;
    return (
      <div
        style={{
          width: '100%',
          maxWidth: '48rem',
          margin: '0 auto',
          padding: pad,
          display: 'flex',
          flexDirection: 'column',
          gap: '1rem',
        }}
      >
        {showDivider && <DateDivider timestamp={msg.timestamp} />}
        <div id={`agent-msg-${msg.id}`}>
          <MessageBubble
            msg={msg}
            isStreaming={isStreaming}
            liveOutput={isStreaming ? liveOutputRef.current : undefined}
          />
        </div>
      </div>
    );
  }, [rows.length]);

  if (!hasMessages) {
    return (
      <div className="haru-chat-empty">
        <TaskSections hideEmpty />
        <div className="haru-chat-empty-body">
          <EmptyState isRunning={isRunning} />
        </div>
      </div>
    );
  }

  return (
    <div style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column', position: 'relative' }}>
      <Virtuoso
        ref={virtuosoRef}
        data={rows}
        computeItemKey={(_index, row) => (row.kind === 'typing' ? 'typing' : `m:${row.msg.id}`)}
        itemContent={renderRow}
        components={{ Header: ThreadHeader, Footer: ThreadTail }}
        atBottomStateChange={setAtBottom}
        followOutput={(isAtBottomNow) => (isAtBottomNow ? 'smooth' : false)}
        style={{
          flex: 1,
          minHeight: 0,
          scrollbarWidth: 'thin',
          scrollbarColor: 'color-mix(in srgb, var(--text-main) 8%, transparent) transparent',
        }}
      />
      <AnimatePresence>
        {!atBottom && (
          <motion.button
            key="jump-to-latest"
            onClick={jumpToLatest}
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 12 }}
            transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
            style={{
              position: 'absolute',
              bottom: 12,
              left: 0,
              right: 0,
              margin: '0 auto',
              width: 'fit-content',
              zIndex: 5,
              display: 'flex',
              alignItems: 'center',
              gap: 7,
              padding: '7px 14px',
              borderRadius: 'var(--radius-container)',
              border: 'none',
              background: 'var(--bg-panel)',
              cursor: 'pointer',
              fontFamily: FONTS.sans,
              fontSize: 'var(--font-sm)',
              color: 'var(--text-muted)',
              fontWeight: 400,
              boxShadow: 'var(--dock-shadow)',
              transition: 'background 0.15s ease, color 0.15s ease',
            }}
            onMouseEnter={(e) => {
              e.currentTarget.style.background = 'var(--bg-hover)';
              e.currentTarget.style.color = 'var(--text-main)';
            }}
            onMouseLeave={(e) => {
              e.currentTarget.style.background = 'var(--bg-panel)';
              e.currentTarget.style.color = 'var(--text-muted)';
            }}
          >
            <PhosphorIcon icon={ArrowDown02Icon} size={12} strokeWidth={2} color="currentColor" />
            <span>Jump to latest</span>
            {isRunning && <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />}
          </motion.button>
        )}
      </AnimatePresence>
    </div>
  );
}

// The store subscriptions above re-render this component on their own, so
// memoizing on the streaming prop only skips parent-driven re-renders; the
// per-token cost is now bounded by Virtuoso's visible range.
export default memo(MessageList, (prev, next) => prev.liveCmdOutput === next.liveCmdOutput);
