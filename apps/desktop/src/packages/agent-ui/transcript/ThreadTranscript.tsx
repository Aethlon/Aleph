import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  ArrowDownIcon,
  ChatCircleDotsIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { Markdown } from '../../../components/chat/render-markdown';
import { Loader } from '../../../packages/motion';
import { CHAT_SUGGESTIONS } from '../suggestions/chatSuggestions';
import type { CanonicalThread } from '../../../lib/agent/thread/useCanonicalThread';
import RuntimeTimeline from '../trace/RuntimeTimeline';
import ThreadRunLine, { threadRunOutcome } from './ThreadRunLine';
import './thread-transcript.css';

function EmptyThread({
  unavailable,
  onSelect,
  onPickThread,
  onNewThread,
}: {
  unavailable: boolean;
  onSelect: (prompt: string) => void;
  onPickThread: () => void;
  onNewThread: () => void;
}) {
  return (
    <div className="haru-thread-empty">
      <span className="haru-thread-empty-icon" aria-hidden="true">
        <PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.5} color="currentColor" />
      </span>
      {unavailable ? (
        <>
          <strong>This thread is not in this project</strong>
          <span>Choose a thread from this project, or start a new one.</span>
          <div className="haru-thread-empty-actions">
            <button type="button" onClick={onPickThread}>Choose thread</button>
            <button type="button" onClick={onNewThread}>New thread</button>
          </div>
        </>
      ) : (
        <>
          <span>Describe a task — Haru plans it, then makes the changes.</span>
          <div className="haru-thread-examples">
            {CHAT_SUGGESTIONS.map((suggestion) => (
              <button
                key={suggestion.label}
                type="button"
                title={suggestion.prompt}
                onClick={() => onSelect(suggestion.prompt)}
              >
                <PhosphorIcon icon={suggestion.icon} size={12} strokeWidth={1.5} color="currentColor" />
                <span>{suggestion.label}</span>
              </button>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

/**
 * Compact thread transcript for the IDE chat.
 *
 * The rows are deliberately quiet: a role label, prose, and a small state line.
 * The ADE keeps its richer run dock; this surface stays light while reading the
 * same canonical thread, queue and live stream.
 *
 * A thread can hold thousands of turns, and every row renders markdown. Only a
 * bounded tail is mounted at a time: older rows are revealed on demand, which
 * keeps a long thread's first paint proportional to the window rather than the
 * whole history. The tail is the part the sticky-scroll behaviour follows, so
 * anchoring stays intact, and rows keep stable `message.id` keys so a reveal
 * never remounts the ones already on screen.
 */
const RENDER_WINDOW = 80;
const RENDER_CHUNK = 80;

export default function ThreadTranscript({
  thread,
  onPickThread,
  onNewThread,
}: {
  thread: CanonicalThread;
  onPickThread: () => void;
  onNewThread: () => void;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottomRef = useRef(true);
  const [atBottom, setAtBottom] = useState(true);
  const messages = thread.messages;
  const lastMessageKey = messages[messages.length - 1]?.id ?? '';
  // The requested window belongs to a thread: a different thread starts from
  // the default without a render pass that mounts the previous thread's full
  // expanded history.
  const [windowState, setWindowState] = useState({ threadId: thread.threadId, size: RENDER_WINDOW });
  const windowSize = windowState.threadId === thread.threadId ? windowState.size : RENDER_WINDOW;
  const windowStart = Math.max(0, messages.length - windowSize);
  const visibleMessages = windowStart > 0 ? messages.slice(windowStart) : messages;
  const pendingAnchorRef = useRef<number | null>(null);
  // The canonical hook drops its live mirror on the terminal transition. Keep
  // the last live text here until the durable transcript contains it, so a
  // finished reply can never disappear between the two reads.
  const [heldReply, setHeldReply] = useState<string | null>(null);
  const lastLiveRef = useRef('');
  const wasRunningRef = useRef(false);
  const lastThreadRef = useRef(thread.threadId);
  if (thread.liveText.trim()) lastLiveRef.current = thread.liveText;

  useEffect(() => {
    if (wasRunningRef.current && !thread.running && lastLiveRef.current.trim()) {
      setHeldReply(lastLiveRef.current.trim());
    }
    if (thread.running) setHeldReply(null);
    wasRunningRef.current = thread.running;
  }, [thread.running]);

  useEffect(() => {
    if (!heldReply) return;
    const normalize = (value: string) => value.replace(/\s+/g, ' ').trim();
    const held = normalize(heldReply);
    if (
      thread.messages.some(
        (message) => message.role === 'assistant' && normalize(message.content).includes(held),
      )
    ) {
      setHeldReply(null);
    }
  }, [heldReply, thread.messages]);

  useEffect(() => {
    if (lastThreadRef.current === thread.threadId) return;
    lastThreadRef.current = thread.threadId;
    setHeldReply(null);
    lastLiveRef.current = '';
    wasRunningRef.current = false;
  }, [thread.threadId]);

  // `quiet` is the thread with nothing in flight to show. Loading is a phase of
  // that state, not a reason to suppress it: the old `empty` folded
  // `!thread.loading` in, which made the loading branch below unreachable.
  const quiet =
    messages.length === 0 &&
    thread.queue.length === 0 &&
    !thread.running;
  const empty = quiet && !thread.loading;
  const terminal = !thread.running ? threadRunOutcome(thread.thread?.status) : null;
  const hasReply = messages.some(
    (message) => message.role === 'assistant' && message.content.trim().length > 0,
  );

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const next = el.scrollHeight - el.scrollTop - el.clientHeight < 48;
    atBottomRef.current = next;
    setAtBottom((previous) => (previous === next ? previous : next));
  };

  const revealEarlier = () => {
    const el = scrollRef.current;
    // Keep the reader's current row under the viewport after older rows are
    // inserted above it.
    pendingAnchorRef.current = el ? el.scrollHeight - el.scrollTop : null;
    setWindowState((previous) => {
      const base = previous.threadId === thread.threadId ? previous.size : RENDER_WINDOW;
      return { threadId: thread.threadId, size: base + RENDER_CHUNK };
    });
  };

  useLayoutEffect(() => {
    const el = scrollRef.current;
    const anchor = pendingAnchorRef.current;
    if (!el || anchor === null) return;
    pendingAnchorRef.current = null;
    el.scrollTop = el.scrollHeight - anchor;
  }, [windowSize]);

  useEffect(() => {
    if (!atBottomRef.current) return;
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [lastMessageKey, thread.liveText, thread.threadId]);

  useEffect(() => {
    atBottomRef.current = true;
    setAtBottom(true);
  }, [thread.threadId]);

  if (thread.loading && quiet) {
    return (
      <div className="haru-thread-state" role="status">
        <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
        <span>Loading thread…</span>
      </div>
    );
  }

  if (empty && (thread.error || (terminal && terminal !== 'completed'))) {
    return (
      <div className="haru-thread-scroll">
        {terminal && (
          <ThreadRunLine outcome={terminal} reason={thread.error} noReply={!hasReply} />
        )}
        {thread.error && (
          <div className="haru-thread-state haru-thread-state--error" role="alert">
            <PhosphorIcon icon={WarningCircleIcon} size={16} strokeWidth={1.8} color="currentColor" />
            <span>{thread.error}</span>
            <button type="button" onClick={() => void thread.refresh()}>Retry</button>
          </div>
        )}
      </div>
    );
  }

  if (empty) {
    return (
      <div className="haru-thread-scroll">
        <EmptyThread
          unavailable={thread.unavailable}
          onSelect={(prompt) => void thread.send(prompt)}
          onPickThread={onPickThread}
          onNewThread={onNewThread}
        />
      </div>
    );
  }

  return (
    <div className="haru-thread-body">
      <div
        ref={scrollRef}
        className="haru-thread-scroll"
        role="region"
        aria-label="Thread transcript"
        onScroll={handleScroll}
      >
        {thread.error && (
          <div className="haru-thread-alert" role="alert">
            <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
            <span>{thread.error}</span>
            <button type="button" onClick={() => void thread.refresh()}>
              Retry
            </button>
          </div>
        )}

        {thread.running && (thread.reconcilePhase === 'unknown' || thread.reconcilePhase === 'stale') && (
          <div className="haru-thread-alert" role="alert">
            <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
            <span>
              {thread.reconcilePhase === 'stale'
                ? 'The backend reports no live run for this thread.'
                : `Run status could not be verified${thread.reconcileError ? `: ${thread.reconcileError}` : '.'}`}
            </span>
            <button
              type="button"
              disabled={thread.reconcileChecking}
              onClick={() => void thread.checkStatus()}
            >
              {thread.reconcileChecking ? 'Checking…' : 'Check status'}
            </button>
            <button type="button" onClick={() => void thread.stop()}>
              Stop
            </button>
          </div>
        )}

        {windowStart > 0 && (
          <button
            type="button"
            className="haru-thread-earlier"
            onClick={revealEarlier}
          >
            Show {Math.min(RENDER_CHUNK, windowStart)} earlier message
            {Math.min(RENDER_CHUNK, windowStart) === 1 ? '' : 's'}
            <span className="haru-thread-earlier-count">{windowStart} hidden</span>
          </button>
        )}

        {visibleMessages.map((message) => {
          // A settled assistant row with no text has nothing to say; its head
          // would be an empty "Haru" label. Running rows keep their dots.
          const emptyReply =
            message.role === 'assistant' &&
            message.content.trim().length === 0 &&
            message.status === 'done';
          if (emptyReply) return null;
          return (
          <article
            key={message.id}
            className="haru-thread-turn"
            data-role={message.role}
            data-live={message.live || undefined}
          >
            <div className="haru-thread-turn-head">
              <span className="haru-thread-role">
                {message.role === 'user' ? 'You' : message.role === 'assistant' ? 'Haru' : 'System'}
              </span>
              {message.status === 'pending' && <span className="haru-thread-meta">sending…</span>}
              {message.status === 'running' && message.live && (
                <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
              )}
              {message.status === 'failed' && <span className="haru-thread-meta is-error">run failed</span>}
            </div>
            {message.role === 'assistant' ? (
              <div className="haru-thread-prose">
                {message.content.trim() ? (
                  <Markdown children={message.content} baseDir={thread.projectDir} />
                ) : message.status === 'failed' ? (
                  <span className="haru-thread-meta is-error">No reply was saved.</span>
                ) : null}
              </div>
            ) : (
              <div className="haru-thread-plain">{message.content}</div>
            )}
          </article>
          );
        })}

        {heldReply && (
          <article className="haru-thread-turn" data-role="assistant" data-held="true">
            <div className="haru-thread-turn-head">
              <span className="haru-thread-role">Haru</span>
              <span className="haru-thread-meta">final reply</span>
            </div>
            <div className="haru-thread-prose">
              <Markdown children={heldReply} baseDir={thread.projectDir} />
            </div>
          </article>
        )}

        {terminal && (
          <ThreadRunLine
            outcome={terminal}
            reason={terminal === 'failed' ? thread.error : undefined}
            noReply={!hasReply && !heldReply}
          />
        )}

        <RuntimeTimeline
          project={thread.projectDir}
          threadId={thread.threadId}
          surface="ide"
        />

        {thread.running && !thread.liveText && (
          <div className="haru-thread-working" role="status">
            <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
            <span>{thread.liveTool ? `Working · ${thread.liveTool}` : 'Working…'}</span>
          </div>
        )}

        {thread.queue.length > 0 && (
          <div className="haru-thread-queue" role="group" aria-label="Queued follow-ups">
            <div className="haru-thread-queue-head">Queued</div>
            {thread.queue.map((item) => (
              <div key={item.id} className="haru-thread-queue-row">
                <span>{item.prompt}</span>
                <button
                  type="button"
                  aria-label={`Cancel queued follow-up: ${item.prompt}`}
                  title="Cancel queued follow-up"
                  onClick={() => void thread.cancelQueued(item.id)}
                >
                  Cancel
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      {!atBottom && (
        <button
          type="button"
          className="haru-thread-latest"
          onClick={() => {
            atBottomRef.current = true;
            setAtBottom(true);
            const el = scrollRef.current;
            if (el) el.scrollTop = el.scrollHeight;
          }}
        >
          <PhosphorIcon icon={ArrowDownIcon} size={11} strokeWidth={2} color="currentColor" />
          Latest
        </button>
      )}
      {thread.unavailable && (
        <div className="haru-thread-unavailable" role="status">
          <span>This thread is not in this project.</span>
          <button type="button" onClick={onPickThread}>Choose thread</button>
          <button type="button" onClick={onNewThread}>New thread</button>
        </div>
      )}
    </div>
  );
}
