import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  ChatCircleDotsIcon as AiChat01Icon,
  WarningCircleIcon as AlertCircleIcon,
  ArrowClockwiseIcon as Refresh01Icon,
} from '@phosphor-icons/react';
import { harnessHistory, harnessTurnStates, type HistoryMessage, type TurnState } from '../lib/api/harness';
import { useHaruStore } from '../store/haruStore';
import { useStore } from '../store';
import { Loader } from '../packages/motion';
import { FONTS } from './agentic/constants';

function formatTime(ts: number) {
  try {
    return new Date(ts).toLocaleString(undefined, {
      month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
    });
  } catch {
    return '';
  }
}

/** History tab: every message in the project across all fresh sessions,
 * newest first, grouped by its originating task. This is the read side of the
 * fresh-session model - the single continuous timeline the chat shows,
 * backed by the appdata DB (agent_events). */
export default function HistoryPanel() {
  const currentProject = useHaruStore((s) => s.currentProject);
  const addNotification = useStore((s) => s.addNotification);
  // The empty state's one action: the timeline is written by the chat, so the
  // only honest thing the panel can offer is to open it.
  const setRightPanelOpen = useStore((s) => s.setRightPanelOpen);
  const [messages, setMessages] = useState<HistoryMessage[]>([]);
  const [states, setStates] = useState<Record<string, TurnState | null>>({});
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);

  const dir = currentProject?.path;

  const refresh = useCallback(async () => {
    if (!dir) return;
    setLoading(true);
    try {
      const history = await harnessHistory(dir, 400);
      setMessages(history);
      // Load the durable per-turn state (files changed, lessons) for each
      // distinct session so the History tab can show what each task touched.
      const seen = new Set<string>();
      const targets = history
        .filter((m) => m.session_id && !seen.has(m.session_id))
        .map((m) => {
          seen.add(m.session_id);
          return m.session_id;
        })
        .slice(0, 20);
      const loaded: Record<string, TurnState | null> = {};
      await Promise.all(
        targets.map(async (sid) => {
          try {
            const st = await harnessTurnStates(dir, sid, 1);
            loaded[sid] = st[st.length - 1] ?? null;
          } catch {
            loaded[sid] = null;
          }
        }),
      );
      setStates((prev) => ({ ...prev, ...loaded }));
      setLoadError(null);
      notifiedError.current = null;
    } catch (e) {
      // Refresh also fires on 'haru:task-refresh', so dedupe before toasting.
      const detail = e instanceof Error ? e.message : String(e);
      setLoadError(`Could not load message history — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        addNotification(`History failed to load — ${detail}`, 'error');
      }
    } finally {
      setLoading(false);
    }
  }, [dir, addNotification]);

  useEffect(() => {
    void refresh();
    // Keep in sync while agent runs finish (task-refresh events).
    const h = () => void refresh();
    window.addEventListener('haru:task-refresh', h);
    return () => window.removeEventListener('haru:task-refresh', h);
  }, [refresh]);

  // Group by goal (the originating task's prompt), newest goal first.
  const groups: { goal: string; startedAt: number; items: HistoryMessage[] }[] = [];
  for (const m of messages) {
    const key = m.goal || '(task)';
    const last = groups[groups.length - 1];
    if (last && last.goal === key) {
      last.items.push(m);
    } else {
      groups.push({ goal: key, startedAt: m.started_at_ms, items: [m] });
    }
  }

  return (
    <div className="haru-side-panel-body" style={{ display: 'flex', flexDirection: 'column', minHeight: 0, overflow: 'hidden' }}>
      <div className="haru-section">
        <span className="haru-section-title" style={{ textTransform: 'none', color: 'var(--text-main)', fontWeight: 500 }}>
          Message history
        </span>
        <span className="haru-section-meta">
          {/* Zero is printed nowhere in this shell: a "0" chip reads as a
              measurement that failed, and absence is expressed as absence. */}
          {messages.length > 0 && (
            <span className="haru-badge" title={`${messages.length} messages`}>
              {messages.length > 999 ? '999+' : messages.length}
            </span>
          )}
          <button
            type="button"
            className="haru-side-panel-close"
            onClick={() => void refresh()}
            title="Refresh history"
            aria-label="Refresh history"
            aria-busy={loading || undefined}
          >
            {loading
              ? <Loader variant="dots" size={3} gap={2} />
              : <PhosphorIcon icon={Refresh01Icon} size={13} strokeWidth={1.6} color="currentColor" />}
          </button>
        </span>
      </div>

      <div style={{ flex: 1, minHeight: 0, overflowY: 'auto', padding: '8px 10px' }}>
        {loadError && (
          <div className="haru-empty" role="alert">
            <span className="haru-empty-icon" style={{ color: 'var(--error)' }}>
              <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.5} color="currentColor" />
            </span>
            <span className="haru-empty-sentence" style={{ color: 'var(--error)' }}>{loadError}</span>
            <button
              type="button"
              className="haru-row"
              style={{ width: 'fit-content', padding: '2px 10px' }}
              onClick={() => void refresh()}
            >
              Retry
            </button>
          </div>
        )}

        {!loadError && messages.length === 0 && !loading && (
          /* Guide §5 empty state: icon, one sentence, one action. The action is
             the only way to fix this state - the timeline is written by the chat
             - so it opens the chat instead of leaving the user to guess. */
          <div className="haru-empty">
            <span className="haru-empty-icon">
              <PhosphorIcon icon={AiChat01Icon} size={22} strokeWidth={1.5} color="currentColor" />
            </span>
            <span className="haru-empty-sentence">
              No messages in this project yet. Every message you send lands here as its own session.
            </span>
            <button
              type="button"
              className="haru-row"
              style={{ width: 'fit-content', padding: '2px 10px' }}
              onClick={() => setRightPanelOpen(true)}
            >
              Open chat with Haru
            </button>
          </div>
        )}

        {!loadError && groups.map((g) => (
          <div key={`${g.startedAt}-${g.goal.slice(0, 24)}`} style={{ marginBottom: 14 }}>
            {/* The goal is a sentence, so it keeps its own case inside the shared
                section metrics: same height, same padding, no shouting. */}
            <div className="haru-section">
              <span className="haru-section-title" style={{ textTransform: 'none', color: 'var(--text-muted)', fontWeight: 500 }}>
                {g.goal}
              </span>
              <span className="haru-section-meta">
                <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', textTransform: 'none', color: 'var(--text-faint)' }}>
                  {formatTime(g.startedAt)}
                </span>
                {(() => {
                  const sid = g.items[0]?.session_id;
                  const state = sid ? states[sid] : undefined;
                  if (!state || state.files_changed.length === 0) return null;
                  return (
                    <span
                      className="haru-badge"
                      data-tone="accent"
                      title={`${state.files_changed.length} file(s) changed · ${state.turns_used} turn(s) · ${state.total_tokens} tokens`}
                    >
                      {state.files_changed.length} changed
                    </span>
                  );
                })()}
              </span>
            </div>
            {(() => {
              const sid = g.items[0]?.session_id;
              const state = sid ? states[sid] : undefined;
              if (!state || state.files_changed.length === 0) return null;
              return (
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, margin: '0 0 6px 8px' }}>
                  {state.files_changed.slice(0, 6).map(([path, action]) => (
                    <span
                      key={path}
                      className="haru-badge"
                      title={`${action}: ${path}`}
                      style={{ maxWidth: 180, overflow: 'hidden', textOverflow: 'ellipsis', display: 'inline-block' }}
                    >
                      {path.split(/[/\\]/).pop()} <span style={{ color: 'var(--accent)' }}>{action}</span>
                    </span>
                  ))}
                  {state.files_changed.length > 6 && (
                    <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
                      +{state.files_changed.length - 6} more
                    </span>
                  )}
                </div>
              );
            })()}
            {g.items.map((m) => (
              <div
                key={`${m.session_id}-${m.seq}`}
                className="haru-row"
                title={m.content}
                style={{
                  color: m.role === 'user' ? 'var(--text-main)' : 'var(--text-dim)',
                  marginBottom: 2,
                }}
              >
                <span className="haru-row-label-mono" style={{ flexShrink: 0, color: m.role === 'user' ? 'var(--accent)' : 'var(--text-faint)', marginRight: 6 }}>
                  {m.role === 'user' ? 'you' : 'haru'}
                </span>
                <span className="haru-row-label">{m.content || '(empty)'}</span>
              </div>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}