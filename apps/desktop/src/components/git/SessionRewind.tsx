// Rewind - restore the files an agent changed, from the snapshots it took
// before it wrote them.
//
// `harness_revert` (backend `agent/revert.rs:134`) has existed since the revert
// snapshots landed and had zero frontend references. The wrapper is in
// `lib/api/dap.ts` (placement note there explains why); this is its surface.
//
// What it does, precisely, because a "rewind" button that overstates itself is
// worse than no button. `maybe_snapshot_before_write` (revert.rs:58) copies a
// file to `{app_data}/reverts/{session}/` immediately *before* the harness
// writes it, and appends `original \t snapshot` to an `index.tsv`. Revert
// replays that index and copies each snapshot back.
//
// So: it restores the pre-agent content of files Haru itself wrote in that
// session, and nothing else. It does not roll back the conversation, the task
// list, lessons, or git state; it does not touch files you edited; and a file
// the agent *created* has no snapshot, so it is not deleted. It is a file-level
// undo with no turn cursor. The confirmation says all of that before the button
// that destroys anything is reachable, and it lists the files by name so the
// decision is informed rather than a leap of faith.
import { useCallback, useEffect, useMemo, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  ArrowBendUpLeftIcon as ArrowTurnBackwardIcon,
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
} from '@phosphor-icons/react';
import { classifyRevertError, harnessRevert, type RevertFailure } from '../../lib/api/dap';
import { harnessProjectThread, type HarnessTaskSection } from '../../lib/api/harness';
import { useStore } from '../../store';
import { FONTS } from '../agentic/constants';
import {
  Divider,
  EASE,
  ErrorBlock,
  GhostButton,
  PanelBody,
  PanelHeader,
  StateBlock,
} from '../cost/PanelChrome';

export interface SessionRewindProps {
  dir: string;
  /** Session whose snapshots will be replayed. */
  sessionId: string;
  /** Goal line, for the header. */
  sessionTitle?: string;
  onRewound?: (restored: number) => void;
  onClose?: () => void;
}

type Phase = 'idle' | 'preview' | 'done';

export default function SessionRewind({
  dir,
  sessionId,
  sessionTitle,
  onRewound,
  onClose,
}: SessionRewindProps) {
  const forceRefreshGit = useStore((s) => s.forceRefreshGit);
  const addNotification = useStore((s) => s.addNotification);
  const loadDirectoryTree = useStore((s) => s.loadDirectoryTree);

  const [phase, setPhase] = useState<Phase>('idle');
  /** Separate from `phase` so the confirm button can show ProgressDots while
   *  the preview - and the file list the user is agreeing to destroy - stays
   *  on screen. */
  const [running, setRunning] = useState(false);
  const [section, setSection] = useState<HarnessTaskSection | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [failure, setFailure] = useState<RevertFailure | null>(null);
  const [restored, setRestored] = useState(0);

  const changedFiles = useMemo(() => section?.files_changed ?? [], [section]);

  const loadPreview = useCallback(async () => {
    if (!dir || !sessionId) return;
    setLoadError(null);
    try {
      const thread = await harnessProjectThread(dir);
      setSection(thread.find((t) => t.session_id === sessionId) ?? null);
    } catch (error) {
      setSection(null);
      setLoadError(error instanceof Error ? error.message : String(error));
    }
  }, [dir, sessionId]);

  useEffect(() => {
    if (phase === 'preview') void loadPreview();
  }, [phase, loadPreview]);

  async function confirm() {
    if (!dir || !sessionId) return;
    setRunning(true);
    setFailure(null);
    try {
      const result = await harnessRevert(dir, sessionId);
      setRestored(result.restored);
      setPhase('done');
      onRewound?.(result.restored);
      forceRefreshGit();
      void loadDirectoryTree();
      addNotification(
        result.restored > 0
          ? `Restored ${result.restored} ${result.restored === 1 ? 'file' : 'files'} to their pre-agent content.`
          : 'Nothing to restore - no snapshot was written for this session.',
        result.restored > 0 ? 'success' : 'info',
      );
    } catch (error) {
      const classified = classifyRevertError(error);
      setFailure(classified);
      setPhase('idle');
    } finally {
      setRunning(false);
    }
  }

  const noSnapshots = failure?.refusal === 'no-snapshots';

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        minHeight: 0,
        height: '100%',
        background: 'var(--bg-surface)',
        color: 'var(--text-main)',
        fontFamily: FONTS.sans,
      }}
    >
      <PanelHeader
        title="Rewind this session"
        subtitle={sessionTitle || sessionId}
        icon={ArrowTurnBackwardIcon}
        actions={
          onClose ? (
            <GhostButton title="Close rewind" onClick={onClose}>
              Close
            </GhostButton>
          ) : null
        }
      />
      <Divider />

      <PanelBody>
        {phase === 'idle' ? (
          <>
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
              Restores the content of files Haru wrote during this session, from the copy it took immediately
              before each write. Nothing else moves: the conversation, the task list, git state, and your own
              edits are untouched, and files the agent created are not deleted.
            </span>
            {failure ? (
              noSnapshots ? (
                <StateBlock
                  icon={
                    <PhosphorIcon icon={Alert02Icon} size={20} strokeWidth={1.4} color="currentColor" />
                  }
                  sentence={failure.message}
                />
              ) : (
                <ErrorBlock sentence={failure.message} detail={failure.detail} onRetry={confirm} />
              )
            ) : null}
            <div>
              <GhostButton title="See what would be restored" tone="error" onClick={() => setPhase('preview')}>
                Review changes
              </GhostButton>
            </div>
          </>
        ) : null}

        {/* No AnimatePresence here on purpose. The preview lists the files the
            user is about to overwrite, so cancelling has to remove it at once - a 200ms collapse would leave the destructive list on screen (and
            still in the DOM) after the user said no. Entering still animates. */}
        {phase === 'preview' ? (
          <motion.div
            key="preview"
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: 'auto' }}
            transition={{ duration: 0.2, ease: EASE }}
            style={{ overflow: 'hidden' }}
          >
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, paddingTop: 2 }}>
              <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
                {loadError
                  ? 'Could not read this session’s file list, so the rewind preview is unavailable.'
                  : changedFiles.length === 0
                    ? 'This session did not record any file changes, so there is nothing to restore.'
                    : `This will overwrite ${changedFiles.length} ${changedFiles.length === 1 ? 'file' : 'files'} with the content they had before Haru touched them.`}
              </span>

              {loadError ? (
                <ErrorBlock
                  sentence="Could not load the file list for this session."
                  detail={loadError}
                  onRetry={loadPreview}
                />
              ) : null}

              <ul
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 2,
                  margin: 0,
                  padding: 0,
                  listStyle: 'none',
                }}
              >
                {changedFiles.map((file, i) => (
                  <li
                    key={`${file.path}-${i}`}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      gap: 7,
                      padding: '4px 7px',
                      borderRadius: 6,
                      background: 'var(--bg-base)',
                    }}
                  >
                    <span
                      style={{
                        fontFamily: FONTS.mono,
                        fontSize: 'var(--font-2xs)',
                        color: 'var(--text-faint)',
                        flex: '0 0 auto',
                      }}
                    >
                      {file.action}
                    </span>
                    <span
                      style={{
                        fontFamily: FONTS.mono,
                        fontSize: 'var(--font-2xs)',
                        color: 'var(--text-main)',
                        flex: 1,
                        minWidth: 0,
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                      title={file.path}
                    >
                      {file.path}
                    </span>
                  </li>
                ))}
              </ul>

              <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-faint)', lineHeight: 1.45 }}>
                This is not a turn cursor. The conversation will still say the work happened, and any commit
                you already made is left alone - use git if you need to go back further.
              </span>

              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                <GhostButton
                  title="Restore the pre-edit content of these files"
                  tone="error"
                  busy={running}
                  disabled={changedFiles.length === 0 || Boolean(loadError)}
                  onClick={confirm}
                >
                  Rewind {changedFiles.length} {changedFiles.length === 1 ? 'file' : 'files'}
                </GhostButton>
                <GhostButton
                  title="Cancel the rewind"
                  onClick={() => setPhase('idle')}
                  disabled={running}
                >
                  <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.7} color="currentColor" />
                  Cancel
                </GhostButton>
              </div>
              {running ? (
                <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
                  Restoring snapshots - do not edit these files until it finishes.
                </span>
              ) : null}
            </div>
          </motion.div>
        ) : null}

        {phase === 'done' ? (
          <StateBlock
            icon={
              <PhosphorIcon icon={CheckmarkCircle01Icon} size={22} strokeWidth={1.4} color="currentColor" />
            }
            sentence={
              restored > 0
                ? `Restored ${restored} ${restored === 1 ? 'file' : 'files'} to their pre-agent content. Open editors still show the old text - reload them.`
                : 'Nothing to restore. No snapshot was written for this session, so no file was changed.'
            }
            action={
              onClose ? (
                <GhostButton title="Close rewind" tone="accent" onClick={onClose}>
                  Done
                </GhostButton>
              ) : null
            }
          />
        ) : null}
      </PanelBody>
    </div>
  );
}
