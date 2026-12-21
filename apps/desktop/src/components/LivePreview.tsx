import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { invoke } from '../lib/transport';
import { globalEventBus } from '../lib/agent/stream/event-bus';
import { useStore } from '../store';
import { FONTS } from './agentic/constants';
import {
  FileCodeIcon,
  XIcon as Cancel01Icon,
  CopyIcon as Copy01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from './PhosphorIcon';

interface ChangedFile {
  path: string;
  action: string;
  ts: number;
}

/** `agent-stream:file_changed` arrives either bridged (`{ payload: {...} }`)
 *  or bare (`{ path, action }`); the bus emits both shapes. */
interface FileChangedEvent {
  payload?: { path?: string; action?: string };
  path?: string;
}

function LivePreview() {
  const [open, setOpen] = useState(false);
  const [files, setFiles] = useState<ChangedFile[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [content, setContent] = useState<string | null>(null);
  const [loadingFile, setLoadingFile] = useState(false);
  const [copied, setCopied] = useState(false);
  const taskSeqRef = useRef(0);

  const sessionIdRef = useRef<string | null>(null);

  // Reset per task: on task start clear; on task_done/finish keep (read-only).
  useEffect(() => {
    const reset = () => {
      setFiles([]);
      setSelected(null);
      setContent(null);
      taskSeqRef.current += 1;
    };
    const unsubChanged = globalEventBus.on('agent-stream:file_changed', (ev: FileChangedEvent) => {
      const path = ev?.payload?.path ?? ev?.path;
      if (!path) return;
      setFiles((prev) => {
        const exists = prev.find((f) => f.path === path);
        if (exists) return prev;
        return [...prev, { path, action: ev?.payload?.action ?? 'modified', ts: Date.now() }];
      });
    });
    const unsubDone = globalEventBus.on('agent-stream:task_done', () => {
      sessionIdRef.current = null;
    });
    window.addEventListener('haru:task-started', reset);
    return () => {
      unsubChanged();
      unsubDone();
      window.removeEventListener('haru:task-started', reset);
    };
  }, []);

  const loadFile = useCallback(async (path: string) => {
    const dir = useStore.getState().currentDir;
    if (!dir) return;
    setSelected(path);
    setLoadingFile(true);
    setContent(null);
    try {
      const res = await invoke<{ content: string }>('agent_read_file', {
        sandboxRoot: dir,
        path,
        maxLines: 600,
      });
      setContent(res?.content ?? '(empty file)');
    } catch (e) {
      setContent(`Failed to read: ${(e as Error)?.message || e}`);
    } finally {
      setLoadingFile(false);
    }
  }, []);

  const copyPath = useCallback((path: string) => {
    navigator.clipboard.writeText(path).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1200);
    }).catch(() => {});
  }, []);

  const fileName = useMemo(() => {
    if (!selected) return '';
    return selected.split(/[/\\]/).pop() || selected;
  }, [selected]);

  return (
    <div style={{ position: 'relative', display: 'inline-flex', alignItems: 'center' }}>
      {(files.length > 0 || open) && (
        <button
          onClick={() => setOpen((v) => !v)}
          className={`haru-status-chip ${open ? 'active' : ''}`}
          title="Files changed this task — click to preview"
          style={{ display: 'flex', alignItems: 'center', gap: 5, color: 'var(--accent)' }}
        >
          <PhosphorIcon icon={FileCodeIcon} size={12} strokeWidth={1.5} color="currentColor" />
          <span>{files.length} file{files.length === 1 ? '' : 's'} changed</span>
        </button>
      )}

      <AnimatePresence>
        {open && (
          <motion.div
            initial={{ opacity: 0, y: 10 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 10 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            className="haru-dock"
            style={{
              position: 'absolute',
              right: 0,
              bottom: 'calc(100% + 10px)',
              zIndex: 400,
              width: 380,
              maxWidth: 'calc(100vw - 40px)',
              height: 'min(480px, 55vh)',
              display: 'flex',
              flexDirection: 'column',
              fontFamily: FONTS.sans,
            }}
          >
            {/* Header */}
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                padding: '8px 10px',
                borderBottom: '1px solid var(--border-subtle)',
                flexShrink: 0,
              }}
            >
              <PhosphorIcon icon={FileCodeIcon} size={14} strokeWidth={1.5} color="var(--accent)" />
              <span style={{ fontSize: 'var(--font-xs)', fontWeight: 500, color: 'var(--text-main)' }}>Live preview</span>
              <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
                {files.length} file{files.length === 1 ? '' : 's'} this task
              </span>
              <div style={{ flex: 1 }} />
              <button
                onClick={() => setOpen(false)}
                style={{
                  display: 'flex', alignItems: 'center', justifyContent: 'center',
                  width: 22, height: 22, borderRadius: 6, border: 'none',
                  background: 'transparent', color: 'var(--text-muted)', cursor: 'pointer',
                }}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} color="currentColor" />
              </button>
            </div>

            <div style={{ display: 'flex', flex: 1, minHeight: 0 }}>
              {/* File list */}
              <div
                style={{
                  width: 150,
                  flexShrink: 0,
                  borderRight: '1px solid var(--border-subtle)',
                  overflowY: 'auto',
                  padding: 4,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 2,
                }}
              >
                {files.length === 0 && (
                  <span style={{ padding: '10px 8px', fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', lineHeight: 1.5 }}>
                    Files the agent changes will appear here live.
                  </span>
                )}
                {files.map((f) => {
                  const name = f.path.split(/[/\\]/).pop() || f.path;
                  const isActive = selected === f.path;
                  return (
                    <button
                      key={f.path}
                      onClick={() => void loadFile(f.path)}
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 6,
                        width: '100%',
                        padding: '5px 7px',
                        borderRadius: 6,
                        border: 'none',
                        cursor: 'pointer',
                        textAlign: 'left',
                        background: isActive ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent',
                        color: isActive ? 'var(--accent)' : 'var(--text-muted)',
                        fontFamily: FONTS.mono,
                        fontSize: 'var(--font-3xs)',
                        overflow: 'hidden',
                      }}
                      title={f.path}
                    >
                      <span
                        style={{
                          width: 5,
                          height: 5,
                          borderRadius: '50%',
                          flexShrink: 0,
                          background: f.action === 'modified' ? 'var(--success)' : 'var(--warning)',
                        }}
                      />
                      <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flex: 1 }}>
                        {name}
                      </span>
                    </button>
                  );
                })}
              </div>

              {/* Content */}
              <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column' }}>
                {selected ? (
                  <>
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 6,
                        padding: '6px 8px',
                        borderBottom: '1px solid var(--border-subtle)',
                        flexShrink: 0,
                      }}
                    >
                      <span
                        style={{
                          flex: 1,
                          fontFamily: FONTS.mono,
                          fontSize: 'var(--font-3xs)',
                          color: 'var(--text-dim)',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                      >
                        {fileName}
                      </span>
                      <button
                        onClick={() => copyPath(selected)}
                        title="Copy path"
                        style={{
                          display: 'flex', alignItems: 'center', gap: 3,
                          padding: '2px 6px', borderRadius: 5, border: 'none',
                          background: 'transparent', color: 'var(--text-faint)',
                          cursor: 'pointer', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono,
                        }}
                      >
                        <PhosphorIcon
                          icon={copied ? CheckmarkCircle02Icon : Copy01Icon}
                          size={11}
                          strokeWidth={1.5}
                          color={copied ? 'var(--success)' : 'currentColor'}
                        />
                        {copied ? 'copied' : 'path'}
                      </button>
                    </div>
                    <div style={{ flex: 1, overflow: 'auto', padding: '8px 10px' }}>
                      {loadingFile ? (
                        <span style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>Reading…</span>
                      ) : (
                        <pre
                          style={{
                            margin: 0,
                            fontFamily: FONTS.mono,
                            fontSize: 'var(--font-2xs)',
                            lineHeight: 1.55,
                            color: 'var(--text-muted)',
                            whiteSpace: 'pre-wrap',
                            wordBreak: 'break-word',
                          }}
                        >
                          {content}
                        </pre>
                      )}
                    </div>
                  </>
                ) : (
                  <div
                    style={{
                      flex: 1,
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'center',
                      padding: 16,
                    }}
                  >
                    <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', textAlign: 'center', lineHeight: 1.6 }}>
                      Select a file to preview its current contents.
                    </span>
                  </div>
                )}
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export default memo(LivePreview);
