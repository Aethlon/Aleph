import { useCallback, useEffect, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  PlayCircleIcon,
} from '@phosphor-icons/react';
import type { TaskDef } from '../../lib/api/tasks';

interface TasksPickDetail {
  tasks: TaskDef[];
  projectRoot: string;
}

const EASE_SNAPPY = [0.4, 0, 0.2, 1] as const;

export function TasksPickModal() {
  const [detail, setDetail] = useState<TasksPickDetail | null>(null);

  useEffect(() => {
    const onPick = (e: Event) => {
      const d = (e as CustomEvent<TasksPickDetail>).detail;
      if (d && Array.isArray(d.tasks)) setDetail(d);
    };
    window.addEventListener('haru:tasks-pick', onPick);
    return () => window.removeEventListener('haru:tasks-pick', onPick);
  }, []);

  const close = useCallback(() => setDetail(null), []);

  useEffect(() => {
    if (!detail) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') { e.stopPropagation(); setDetail(null); }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [detail]);

  const run = useCallback((task: TaskDef) => {
    const root = detail?.projectRoot;
    setDetail(null);
    if (!root) return;
    void import('../../lib/commands/haruCommands').then((m) =>
      m.runTaskInVisibleTab(root, task.label, task.shell ?? undefined),
    );
  }, [detail]);

  return (
    <AnimatePresence>
      {detail && (
        <motion.div
          initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
          transition={{ duration: 0.12 }}
          onClick={close}
          style={{
            position: 'fixed', inset: 0, zIndex: 10000,
            background: 'rgba(0,0,0,0.45)',
            display: 'flex', alignItems: 'flex-start', justifyContent: 'center',
            paddingTop: '18vh',
          }}
        >
          <motion.div
            role="dialog" aria-label="Run task"
            initial={{ y: 8, scale: 0.97, opacity: 0 }}
            animate={{ y: 0, scale: 1, opacity: 1 }}
            exit={{ y: 4, scale: 0.98, opacity: 0 }}
            transition={{ duration: 0.18, ease: EASE_SNAPPY }}
            onClick={(e) => e.stopPropagation()}
            onKeyDown={undefined}
            style={{
              width: 440, maxHeight: 420, display: 'flex', flexDirection: 'column',
              background: 'var(--bg-elevated, var(--bg-panel, var(--bg)))',
              border: '1px solid var(--border)', borderRadius: 10,
              boxShadow: 'var(--shadow-lg, 0 16px 48px rgba(0,0,0,0.4))',
              overflow: 'hidden',
            }}
          >
            <div style={{
              display: 'flex', alignItems: 'center', gap: 8,
              padding: '10px 12px', borderBottom: '1px solid var(--border)',
            }}>
              <PhosphorIcon icon={PlayCircleIcon} size={14} color="var(--accent)" />
              <span style={{
                fontSize: 'var(--font-xs)', fontWeight: 600, fontFamily: 'var(--font-ui)',
                color: 'var(--text)', flex: 1,
              }}>Run Task</span>
              <button
                onClick={close} aria-label="Close"
                style={{
                  display: 'flex', alignItems: 'center', justifyContent: 'center',
                  width: 22, height: 22, borderRadius: 5, border: 'none',
                  background: 'transparent', color: 'var(--text-muted)', cursor: 'pointer',
                }}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} />
              </button>
            </div>
            <div style={{ overflowY: 'auto', padding: 6 }}>
              {detail.tasks.map((t) => (
                <button
                  key={t.label}
                  onClick={() => run(t)}
                  style={{
                    display: 'flex', alignItems: 'center', gap: 8, width: '100%',
                    padding: '7px 9px', borderRadius: 6, border: 'none',
                    background: 'transparent', cursor: 'pointer', textAlign: 'left',
                  }}
                  onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--bg-hover)'; }}
                  onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
                >
                  <span style={{
                    fontSize: 'var(--font-xs)', fontFamily: 'var(--font-mono)', color: 'var(--text)', flex: 1,
                    overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  }}>{t.label}</span>
                  {t.group && (
                    <span style={{
                      fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)',
                      color: 'var(--accent)', background: 'var(--accent-bg, var(--bg-hover))',
                      border: '1px solid var(--border)', borderRadius: 999, padding: '1px 7px',
                      textTransform: 'uppercase', letterSpacing: 0.4,
                    }}>{t.group}</span>
                  )}
                  <span
                    title={t.command}
                    style={{
                      fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-muted)',
                      maxWidth: 150, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                    }}
                  >{t.command}</span>
                </button>
              ))}
            </div>
            <div style={{
              padding: '7px 12px', borderTop: '1px solid var(--border)',
              fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-muted)',
            }}>
              Enter runs selected · esc closes · tasks live in .haru/tasks.json
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
