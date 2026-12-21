/**
 * EditorConflictPrompt - raised when a harness write lands on a buffer the user
 * has already edited. `editorHarnessSync` parks the incoming text and emits
 * `haru:editor-conflict`; nothing may overwrite the buffer until the user picks
 * a side, so this prompt is the only exit from that state.
 *
 * The parked state is read from `useEditorTabStore` rather than held here,
 * because only ONE editor is mounted per pane now: the write can land on a file
 * that is not on screen, and a `useState` in a component that only exists for
 * the visible file would lose the conflict the moment the user switched tabs.
 * MonacoEditor records the flag against the path; this prompt renders it.
 */
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  CheckIcon as Tick02Icon,
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';
import { useEditorTabStore } from '../../store';
import { resolveConflict } from '../../lib/editor/editorHarnessSync';
import './editor-overlays.css';

const EASE = [0.16, 1, 0.3, 1] as const;

export default function EditorConflictPrompt({
  path,
  fileName,
  onResolved,
}: {
  path: string;
  fileName: string;
  onResolved?: (choice: 'keep-mine' | 'accept-agent') => void;
}) {
  const open = useEditorTabStore((s) => s.editorTabs[path]?.conflict === true);

  if (!open) return null;

  const choose = (choice: 'keep-mine' | 'accept-agent') => {
    resolveConflict(path, choice);
    useEditorTabStore.getState().patchEditorTab(path, { conflict: false });
    onResolved?.(choice);
  };

  return (
    <motion.div
      className="haru-editor-conflict"
      role="alertdialog"
      aria-label="Edit conflict"
      initial={{ opacity: 0, y: 10 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: 6 }}
      transition={{ duration: 0.18, ease: EASE }}
    >
      <div className="haru-editor-conflict__title">
        <PhosphorIcon icon={Alert02Icon} size={14} strokeWidth={1.6} color="currentColor" />
        <span>Haru rewrote {fileName} while you were editing it</span>
      </div>
      <div className="haru-editor-conflict__body">
        Your unsaved changes are still here. Keep them and let Haru re-apply its write
        later, or take Haru&apos;s version and lose the edits you have not saved.
      </div>
      <div className="haru-editor-conflict__actions">
        <button
          type="button"
          className="haru-editor-conflict__btn"
          onClick={() => choose('keep-mine')}
          title="Keep your unsaved buffer and discard the incoming write"
        >
          <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.6} color="currentColor" />
          <span>Keep mine</span>
        </button>
        <button
          type="button"
          className="haru-editor-conflict__btn haru-editor-conflict__btn--primary"
          onClick={() => choose('accept-agent')}
          title="Replace the buffer with Haru's version"
        >
          <PhosphorIcon icon={Tick02Icon} size={13} strokeWidth={1.6} color="currentColor" />
          <span>Use Haru&apos;s version</span>
        </button>
      </div>
    </motion.div>
  );
}
