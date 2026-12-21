import { memo, useEffect, useState, useCallback, type CSSProperties } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { harnessListSessions, harnessAbort, type HarnessSession } from '../lib/api/harness';
import { openAgentWindow } from '../lib/windowAgent';

const POLL_MS = 5000;

const STAGE_LABELS: Record<string, string> = {
  understand: 'Understand',
  explore: 'Explore',
  plan: 'Plan',
  build: 'Build',
  verify: 'Verify',
  reflect: 'Reflect',
};

function formatElapsed(startedAtMs: number, now: number): string {
  const totalSec = Math.max(0, Math.floor((now - startedAtMs) / 1000));
  const hours = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  const secs = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, '0');
  return hours > 0 ? `${hours}:${pad(mins)}:${pad(secs)}` : `${pad(mins)}:${pad(secs)}`;
}

function stageText(session: HarnessSession): string {
  if (session.error) return 'error';
  if (!session.current_stage) return '';
  return STAGE_LABELS[session.current_stage] ?? session.current_stage;
}

const STOP_BUTTON_STYLE: CSSProperties = {
  flexShrink: 0,
  cursor: 'pointer',
  padding: '2px 8px',
  borderRadius: 5,
  border: '1px solid color-mix(in srgb, var(--error) 30%, transparent)',
  background: 'color-mix(in srgb, var(--error) 10%, transparent)',
  color: 'var(--error)',
  fontSize: 'var(--font-3xs)',
  fontFamily: 'var(--font-mono, monospace)',
  fontWeight: 600,
};

function SessionRow({
  session,
  now,
  onStop,
}: {
  session: HarnessSession;
  now: number;
  onStop: (sessionId: string) => void;
}) {
  const stage = stageText(session);
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        padding: '5px 8px',
        minWidth: 0,
        borderRadius: 6,
      }}
    >
      {session.task_seq != null && (
        <span
          style={{
            fontFamily: 'var(--font-mono, monospace)',
            fontSize: 'var(--font-3xs)',
            color: 'var(--accent)',
            flexShrink: 0,
          }}
        >
          T{session.task_seq}
        </span>
      )}
      {stage && (
        <span
          style={{
            fontFamily: 'var(--font-mono, monospace)',
            fontSize: 'var(--font-3xs)',
            fontWeight: 600,
            textTransform: 'uppercase',
            letterSpacing: '0.04em',
            color: session.error ? 'var(--error)' : 'var(--success)',
            flexShrink: 0,
          }}
        >
          {stage}
        </span>
      )}
      <span
        style={{
          fontFamily: 'var(--font-mono, monospace)',
          fontSize: 'var(--font-3xs)',
          color: 'var(--text-dim)',
          flexShrink: 0,
        }}
      >
        {formatElapsed(session.started_at_ms, now)}
      </span>
      <span
        style={{
          flex: 1,
          minWidth: 0,
          overflow: 'hidden',
          textOverflow: 'ellipsis',
          whiteSpace: 'nowrap',
          color: 'var(--text-muted)',
        }}
      >
        {(session.prompt || '').slice(0, 40)}
      </span>
      <button onClick={() => onStop(session.session_id)} style={STOP_BUTTON_STYLE}>
        Stop
      </button>
    </div>
  );
}

function HarnessSessionsBadge() {
  const [running, setRunning] = useState<HarnessSession[]>([]);
  const [open, setOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());

  const poll = useCallback(async () => {
    if (document.visibilityState !== 'visible') return;
    try {
      const sessions = await harnessListSessions();
      setRunning((sessions || []).filter((s) => s.status === 'running'));
    } catch {
      setRunning([]);
    }
  }, []);

  useEffect(() => {
    poll();
    const id = window.setInterval(poll, POLL_MS);
    document.addEventListener('visibilitychange', poll);
    return () => {
      window.clearInterval(id);
      document.removeEventListener('visibilitychange', poll);
    };
  }, [poll]);

  const hasRunning = running.length > 0;

  useEffect(() => {
    if (!hasRunning) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [hasRunning]);

  const handleStop = async (sessionId: string) => {
    try {
      await harnessAbort(sessionId);
      setRunning((prev) => prev.filter((s) => s.session_id !== sessionId));
    } catch {
      // non-fatal — next poll reconciles
    }
  };

  const primary = running[0];
  const primaryStage = primary ? stageText(primary) : '';

  return (
    <AnimatePresence>
      {running.length > 0 && (
        <motion.div
          initial={{ opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: 8 }}
          transition={{ duration: 0.18, ease: 'easeOut' }}
          style={{
            position: 'fixed',
            left: 14,
            bottom: 30,
            zIndex: 300,
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'flex-start',
          }}
        >
          {running.length > 1 && (
            <AnimatePresence>
              {open && (
                <motion.div
                  initial={{ opacity: 0, y: 4, scale: 0.98 }}
                  animate={{ opacity: 1, y: 0, scale: 1 }}
                  exit={{ opacity: 0, y: 4, scale: 0.98 }}
                  transition={{ duration: 0.15, ease: 'easeOut' }}
                  style={{
                    position: 'absolute',
                    bottom: 'calc(100% + 8px)',
                    left: 0,
                    width: 320,
                    maxHeight: 320,
                    overflowY: 'auto',
                    padding: '4px',
                    borderRadius: 10,
                    background: 'color-mix(in srgb, var(--bg-panel) 97%, transparent)',
                    border: '1px solid color-mix(in srgb, var(--accent) 25%, transparent)',
                    boxShadow: 'var(--elevation-modal)',
                    fontFamily: 'var(--font-mono, monospace)',
                    fontSize: 'var(--font-3xs)',
                    color: 'var(--text-main)',
                    backdropFilter: 'blur(10px)',
                  }}
                >
                  <div
                    style={{
                      padding: '4px 8px 6px',
                      fontSize: 'var(--font-3xs)',
                      color: 'var(--text-dim)',
                      textTransform: 'uppercase',
                      letterSpacing: '0.06em',
                    }}
                  >
                    {running.length} running harness session{running.length === 1 ? '' : 's'}
                  </div>
                  {running.map((session) => (
                    <SessionRow key={session.session_id} session={session} now={now} onStop={handleStop} />
                  ))}
                </motion.div>
              )}
            </AnimatePresence>
          )}
          <div
            role="button"
            title="Open agent window"
            onClick={() => {
              if (running.length > 1) setOpen((v) => !v);
              void openAgentWindow();
            }}
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              maxWidth: 420,
              padding: '5px 8px 5px 10px',
              borderRadius: 'var(--radius-sm)',
              background: 'color-mix(in srgb, var(--bg-panel) 96%, transparent)',
              border: '1px solid color-mix(in srgb, var(--accent) 25%, transparent)',
              boxShadow: 'var(--elevation-modal)',
              fontFamily: 'var(--font-mono, monospace)',
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-main)',
              backdropFilter: 'blur(8px)',
              cursor: 'pointer',
            }}
          >
            <motion.span
              animate={{ opacity: [0.3, 1, 0.3] }}
              transition={{ duration: 1.4, repeat: Infinity }}
              style={{
                width: 6,
                height: 6,
                borderRadius: '50%',
                background: 'var(--accent)',
                boxShadow: '0 0 6px color-mix(in srgb, var(--accent) 60%, transparent)',
                flexShrink: 0,
              }}
            />
            <span
              style={{
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
                flex: 1,
                minWidth: 0,
              }}
            >
              {running.length > 1
                ? `${running.length} harness sessions running${open ? ' ▴' : ' ▾'}`
                : `${primary?.task_seq != null ? `Task ${primary.task_seq} · ` : ''}${(primary?.prompt || '').slice(0, 60)}`}
            </span>
            {running.length === 1 && (
              <span
                style={{
                  fontFamily: 'var(--font-mono, monospace)',
                  color: 'var(--text-dim)',
                  flexShrink: 0,
                }}
              >
                {primary ? formatElapsed(primary.started_at_ms, now) : ''}
              </span>
            )}
            {running.length === 1 && primaryStage && (
              <span
                style={{
                  fontFamily: 'var(--font-mono, monospace)',
                  fontSize: 'var(--font-3xs)',
                  fontWeight: 600,
                  textTransform: 'uppercase',
                  letterSpacing: '0.04em',
                  color: primary?.error ? 'var(--error)' : 'var(--success)',
                  flexShrink: 0,
                }}
              >
                {primaryStage}
              </span>
            )}
            {running.length === 1 && primary && (
              <button
                onClick={(e) => {
                  e.stopPropagation();
                  handleStop(primary.session_id);
                }}
                style={STOP_BUTTON_STYLE}
              >
                Stop
              </button>
            )}
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

export default memo(HarnessSessionsBadge);
