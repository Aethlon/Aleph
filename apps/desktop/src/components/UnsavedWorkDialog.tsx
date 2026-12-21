// UnsavedWorkDialog - exit guard for unsaved editor buffers, plus a small
// single-file confirm used when closing a dirty slide-panel tab.
import { useState, type CSSProperties } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from './PhosphorIcon';
import {
  FloppyDiskIcon,
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import { invoke } from '../lib/transport';
import { useStore } from '../store';
import { sandboxRoot } from '../lib/api/files';
import { monaco, pathToUri } from '../lib/editor/monacoSetup';
import { disposeMonacoForPath } from './editor/MonacoEditor';

const EASE = [0.16, 1, 0.3, 1] as const;

async function saveFileFromModel(path: string): Promise<boolean> {
  try {
    const model = monaco.editor.getModel(monaco.Uri.parse(pathToUri(path)));
    const content = model?.getValue();
    if (content === undefined) return false;
    await invoke('fs_write_file', { path, content, sandboxRoot: sandboxRoot() });
    useStore.getState().setFileDirty(path, false);
    return true;
  } catch {
    return false;
  }
}

const buttonBase: CSSProperties = {
  padding: '7px 16px',
  borderRadius: 7,
  fontSize: 'var(--font-xs)',
  fontFamily: 'var(--font-sans)',
  fontWeight: 500,
  cursor: 'pointer',
  border: 'none',
  transition: 'background 0.15s ease, color 0.15s ease, border-color 0.15s ease, opacity 0.15s ease',
};

interface UnsavedWorkDialogProps {
  onExit: () => void;
  onCancel: () => void;
}

export function UnsavedWorkDialog({ onExit, onCancel }: UnsavedWorkDialogProps) {
  const [saving, setSaving] = useState(false);
  const dirty = useStore((s) => s.dirtyFiles);

  const saveAll = async () => {
    setSaving(true);
    try {
      for (const path of dirty) {
        const model = monaco.editor.getModel(monaco.Uri.parse(pathToUri(path)));
        if (model) {
          await invoke('fs_write_file', { path, content: model.getValue(), sandboxRoot: sandboxRoot() });
        }
        useStore.getState().setFileDirty(path, false);
      }
      onExit();
    } catch {
      setSaving(false);
    }
  };

  const leave = () => {
    for (const path of dirty) useStore.getState().setFileDirty(path, false);
    onExit();
  };

  const shown = dirty.slice(0, 8);
  const overflow = dirty.length - shown.length;

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.18, ease: EASE }}
      style={{
        position: 'fixed', inset: 0, zIndex: 600,
        background: 'color-mix(in srgb, var(--bg-deep) 70%, transparent)',
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        padding: 24,
      }}
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.96 }}
        animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: 0.96 }}
        transition={{ duration: 0.18, ease: EASE }}
        className="haru-dock"
        style={{
          width: '100%', maxWidth: 480,
          background: 'var(--bg-surface)',
          borderRadius: 'var(--dock-radius)',
          boxShadow: 'var(--dock-shadow)',
          padding: 'calc(var(--dock-gap) * 1.5)',
          color: 'var(--text-main)',
          fontFamily: 'var(--font-sans)',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 14 }}>
          <div style={{
            width: 30, height: 30, borderRadius: 'var(--radius-sm)', flexShrink: 0,
            background: 'color-mix(in srgb, var(--warning) 12%, transparent)',
            border: '1px solid color-mix(in srgb, var(--warning) 35%, transparent)',
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            color: 'var(--warning)',
          }}>
            <PhosphorIcon icon={FloppyDiskIcon} size={15} strokeWidth={1.5} color="currentColor" />
          </div>
          <div style={{ fontSize: 'var(--font-md)', fontWeight: 600 }}>Unsaved changes</div>
        </div>

        {shown.length > 0 && (
          <div style={{
            maxHeight: 220, overflowY: 'auto', marginBottom: 14,
            border: '1px solid var(--border-subtle)', borderRadius: 'var(--radius-sm)',
            background: 'var(--bg-deep)', padding: '6px 0',
          }}>
            {shown.map((path) => (
              <div
                key={path}
                style={{
                  padding: '5px 12px',
                  fontSize: 'var(--font-2xs)',
                  fontFamily: 'var(--font-mono)',
                  color: 'var(--text-muted)',
                  whiteSpace: 'nowrap',
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                }}
              >
                {path}
              </div>
            ))}
            {overflow > 0 && (
              <div style={{ padding: '5px 12px', fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)' }}>
                +{overflow} more
              </div>
            )}
          </div>
        )}

        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.5, marginBottom: 18 }}>
          Save your work before exiting, or leave without saving.
        </div>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button
            type="button"
            onClick={onCancel}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid var(--border)', color: 'var(--text-muted)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-muted)'; }}
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={leave}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid color-mix(in srgb, var(--error) 45%, transparent)', color: 'var(--error)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 12%, transparent)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            Leave without saving
          </button>
          <button
            type="button"
            onClick={() => void saveAll()}
            disabled={saving}
            style={{ ...buttonBase, background: 'var(--accent)', color: 'var(--accent-fg)', opacity: saving ? 0.6 : 1 }}
            onMouseEnter={(e) => { if (!saving) e.currentTarget.style.opacity = '0.85'; }}
            onMouseLeave={(e) => { if (!saving) e.currentTarget.style.opacity = '1'; }}
          >
            Save all
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

interface UnsavedFileConfirmProps {
  path: string;
  onCancel: () => void;
}

export function UnsavedFileConfirm({ path, onCancel }: UnsavedFileConfirmProps) {
  const [busy, setBusy] = useState(false);
  const name = path.split(/[/\\]/).pop() || path;

  const saveAndClose = async () => {
    setBusy(true);
    try {
      await saveFileFromModel(path);
    } finally {
      setBusy(false);
    }
    disposeMonacoForPath(path);
    useStore.getState().closeSlidePanelTab(path);
    onCancel();
  };

  const discardAndClose = () => {
    disposeMonacoForPath(path);
    useStore.getState().setFileDirty(path, false);
    useStore.getState().closeSlidePanelTab(path);
    onCancel();
  };

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.18, ease: EASE }}
      style={{
        position: 'fixed', inset: 0, zIndex: 600,
        background: 'color-mix(in srgb, var(--bg-deep) 70%, transparent)',
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        padding: 24,
      }}
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.96 }}
        animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: 0.96 }}
        transition={{ duration: 0.18, ease: EASE }}
        className="haru-dock"
        style={{
          width: '100%', maxWidth: 420,
          background: 'var(--bg-surface)',
          borderRadius: 'var(--dock-radius)',
          boxShadow: 'var(--dock-shadow)',
          padding: 'calc(var(--dock-gap) * 1.5)',
          color: 'var(--text-main)',
          fontFamily: 'var(--font-sans)',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 10 }}>
          <div style={{
            width: 30, height: 30, borderRadius: 'var(--radius-sm)', flexShrink: 0,
            background: 'color-mix(in srgb, var(--warning) 12%, transparent)',
            border: '1px solid color-mix(in srgb, var(--warning) 35%, transparent)',
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            color: 'var(--warning)',
          }}>
            <PhosphorIcon icon={AlertCircleIcon} size={15} strokeWidth={1.5} color="currentColor" />
          </div>
          <div style={{ fontSize: 'var(--font-md)', fontWeight: 600 }}>Unsaved changes</div>
        </div>

        <div
          style={{
            padding: '7px 10px', marginBottom: 14, borderRadius: 6,
            background: 'var(--bg-deep)', border: '1px solid var(--border-subtle)',
            fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-muted)',
            whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis',
          }}
          title={path}
        >
          {name}
        </div>

        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.5, marginBottom: 18 }}>
          This file has unsaved changes. Save them before closing, or discard and close.
        </div>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button
            type="button"
            onClick={onCancel}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid var(--border)', color: 'var(--text-muted)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-muted)'; }}
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={discardAndClose}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid color-mix(in srgb, var(--error) 45%, transparent)', color: 'var(--error)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 12%, transparent)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            Discard & close
          </button>
          <button
            type="button"
            onClick={() => void saveAndClose()}
            disabled={busy}
            style={{ ...buttonBase, background: 'var(--accent)', color: 'var(--accent-fg)', opacity: busy ? 0.6 : 1 }}
            onMouseEnter={(e) => { if (!busy) e.currentTarget.style.opacity = '0.85'; }}
            onMouseLeave={(e) => { if (!busy) e.currentTarget.style.opacity = '1'; }}
          >
            Save & close
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}
