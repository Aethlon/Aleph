import { useEffect, useState, useCallback, useMemo } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { useStore } from '../../store';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ChatCircleIcon as Message02Icon,
  ClockIcon as Clock01Icon,
} from '@phosphor-icons/react';
import { memoryApi, ConversationSummary } from '../../lib/api/memory';
import { Loader } from '../../packages/motion';
import { ListOverflow, useBoundedList } from './boundedList';
import './memory.css';

function parseTopics(raw: string | undefined | null): string[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

export default function SessionsView() {
  const cdir = useStore((s) => s.currentDir);
  const [sessions, setSessions] = useState<ConversationSummary[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(false);
  const fetchSessions = useCallback(async (dir: string) => {
    if (!dir) return;
    setSessionsLoading(true);
    try {
      const res = await memoryApi.getConversationSummaries(dir);
      setSessions(res || []);
    } catch (e) {
      console.error('Failed to fetch conversation summaries:', e);
    } finally {
      setSessionsLoading(false);
    }
  }, []);

  useEffect(() => {
    if (cdir) fetchSessions(cdir);
  }, [cdir, fetchSessions]);

  // `key_topics` is a JSON string - parse once per data change instead of
  // once per render for every session in the timeline.
  const rows = useMemo(
    () => sessions.map((s) => ({ s, topics: parseTopics(s.key_topics) })),
    [sessions],
  );
  const list = useBoundedList(rows);

  if (sessionsLoading) {
    return (
      <div className="haru-memory-loading" style={{ flex: 1 }}>
        <Loader variant="dots" />
      </div>
    );
  }

  if (!sessions.length) {
    return (
      <div className="haru-empty" style={{ flex: 1 }}>
        <span className="haru-empty-icon">
          <PhosphorIcon icon={Message02Icon} size={24} strokeWidth={1.5} />
        </span>
        <span className="haru-empty-sentence">No memory yet</span>
        <span className="haru-empty-hint">
          Run an agent to populate project memory.
        </span>
      </div>
    );
  }

  return (
    <div className="haru-memory-scroll-list">
      {/* The timeline gutter is `--panel-pad` (1.25rem was close enough to be
          arbitrary); the entries themselves are `.haru-memory-card`s, so a
          session reads as one record rather than a dot, a date and a box. */}
      <div style={{ position: 'relative', paddingLeft: 'var(--panel-pad)' }}>
        {/* Timeline line */}
        <div style={{ position: 'absolute', left: '0.35rem', top: 8, bottom: 8, width: 1.5, background: 'linear-gradient(to bottom, var(--overlay-active), var(--overlay-hover))', borderRadius: 1 }} />

        <AnimatePresence>
          {list.visible.map(({ s, topics }, idx) => (
            <motion.div
              key={s.id}
              initial={{ opacity: 0, x: -8 }}
              animate={{ opacity: 1, x: 0 }}
              transition={{ duration: 0.18, delay: Math.min(idx, 8) * 0.04, ease: [0.16, 1, 0.3, 1] }}
              style={{ position: 'relative', paddingBottom: 'var(--memory-card-gap)' }}
            >
              {/* Timeline dot. Centred on the gutter line rather than nudged by a
                  hardcoded offset, so it stays on the line if the gutter token
                  ever moves. */}
              <div
                style={{
                  position: 'absolute',
                  left: 'calc(-1 * var(--panel-pad))',
                  top: 'calc(var(--row-h) / 2)',
                  width: 8,
                  height: 8,
                  borderRadius: '50%',
                  background: 'var(--accent-2, var(--info))',
                  boxShadow: '0 0 8px color-mix(in srgb, var(--info) 40%, transparent)',
                  border: '2px solid var(--bg-deep)',
                  transform: 'translateX(-50%)',
                }}
              />

              {/* Time + message count, on the shell's chip height. */}
              <div className="haru-memory-card-head">
                <div className="haru-memory-chips" style={{ flexWrap: 'nowrap' }}>
                  <span className="haru-memory-fact" style={{ color: 'var(--text-dim)' }}>
                    <PhosphorIcon icon={Clock01Icon} size={10} strokeWidth={1.8} />
                    {new Date(s.compressed_at).toLocaleDateString(undefined, { month: 'short', day: 'numeric' })} at {new Date(s.compressed_at).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}
                  </span>
                  <span
                    className="haru-memory-fact"
                    style={{ background: 'color-mix(in srgb, var(--info) 12%, transparent)', color: 'var(--accent-2, var(--info))' }}
                  >
                    {s.message_count} msgs
                  </span>
                </div>
              </div>

              {/* Summary */}
              <div className="haru-memory-card">
                <div className="haru-memory-card-body" style={{ color: 'var(--text-main)' }}>
                  {s.summary}
                </div>

                {/* Key topics */}
                {topics.length > 0 && (
                  <div className="haru-memory-chips">
                    {topics.map((t, i) => (
                      <span
                        key={i}
                        className="haru-badge"
                        style={{ background: 'color-mix(in srgb, var(--info) 12%, transparent)', color: 'var(--accent-2, var(--info))' }}
                      >
                        {t}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            </motion.div>
          ))}
        </AnimatePresence>
        <ListOverflow hidden={list.hidden} onShowAll={list.showAll} />
      </div>
    </div>
  );
}
