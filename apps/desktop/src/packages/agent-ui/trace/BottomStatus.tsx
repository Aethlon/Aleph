import { memo, useEffect, useState, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { listen } from '@tauri-apps/api/event';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  ChatCircleDotsIcon as CommentAdd01Icon,
  WarningCircleIcon as AlertCircleIcon,
  WarningCircleIcon as Alert02Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';
import { useAgentRunStore, isConfirmedLiveRun, runMatchesProject } from '../../../store/agentRunStore';
import { useThreadActivity } from '../../../lib/agent/thread/threadActivity';
import { getDiagnosticSummary, type DiagnosticSummary } from '../../../lib/api/diagnostics';
import { useEditorStatus } from '../../../hooks/useEditorStatus';
import { extForName } from '../../../lib/editor/monacoSetup';
import { useLspStore } from '../../../lib/lsp/lspStore';
import { recordedFailures } from '../../../lib/lsp/failures';
import { LspStatusIndicator } from '../../../components/lsp';
import { FONTS, FONT_SIZES } from '../../../components/agentic/constants';
import { Loader } from '../../../packages/motion';
import LivePreview from '../../../components/LivePreview';

function phaseLabel(phase: string): string {
  switch (phase) {
    case 'Scanning project':
      return 'scanning project';
    case 'Building symbols':
      return 'building symbols';
    case 'Updating importance':
      return 'updating importance';
    case 'Building graph':
      return 'building graph';
    case 'Idle':
      return 'indexed';
    default:
      return phase.toLowerCase();
  }
}

function BottomStatus() {
  const currentDir = useStore((s) => s.currentDir);
  const activityCount = useThreadActivity((s) =>
    s.projectDir === currentDir ? s.messageCount : 0,
  );
  const activityRunning = useThreadActivity((s) =>
    s.projectDir === currentDir && s.running,
  );
  const activeTask = useStore((s) => s.activeTask);
  const repoContextStatus = useStore((s) => s.repoContextStatus);
  const repoContextError = useStore((s) => s.repoContextError);
  const isRunning = activeTask?.status === 'running' || activityRunning;

  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const indexerDetail = useHaruStore((s) => s.indexerDetail);
  const indexError = useHaruStore((s) => s.indexError);
  const lastIndexSummary = useHaruStore((s) => s.lastIndexSummary);
  const indexVersion = useHaruStore((s) => s.indexVersion);
  const startIndexing = useHaruStore((s) => s.startIndexing);
  const stopIndexing = useHaruStore((s) => s.stopIndexing);

  const indexedCount = indexerDetail?.cached_files ?? 0;
  const totalCount = indexedCount + (indexerDetail?.queued_files ?? 0);
  const activeFile = indexerDetail?.active_file ?? null;

  const isIndexing = indexingStatus === 'indexing' || indexingStatus === 'starting' || indexingStatus === 'Active';

  const [doneFlash, setDoneFlash] = useState<typeof lastIndexSummary>(null);
  const prevIndexVersionRef = useRef(indexVersion);

  useEffect(() => {
    if (indexVersion === prevIndexVersionRef.current) return;
    prevIndexVersionRef.current = indexVersion;
    if (indexVersion > 0 && lastIndexSummary) {
      setDoneFlash(lastIndexSummary);
      const timer = setTimeout(() => setDoneFlash(null), 3000);
      return () => clearTimeout(timer);
    }
  }, [indexVersion, lastIndexSummary]);

  const dirName = currentDir ? currentDir.split(/[/\\]/).pop() || currentDir : '-';

  const progressPct = totalCount > 0
    ? Math.min(100, Math.max(0, Math.round((indexedCount / totalCount) * 100)))
    : 0;

  return (
    <motion.div
      role="status"
      aria-live="polite"
      aria-label="Workspace status"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={{ delay: 0.2, duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
      className="haru-statusbar"
      style={{
        flexShrink: 0,
        display: 'flex', alignItems: 'center', gap: 8,
        fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)',
        letterSpacing: '0.01em',
        position: 'relative',
      }}
    >
      <span className="haru-status-chip haru-status-dir" title={currentDir || dirName} style={{ color: 'var(--text-muted)' }}>{dirName}</span>
      <span style={{ opacity: 0.3 }}>/</span>

      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }} aria-label={`Task ${isRunning ? 'running' : doneFlash ? 'done' : 'idle'}`}>
        <motion.span
          aria-hidden="true"
          animate={isRunning ? { opacity: [0.3, 1, 0.3] } : { opacity: 1 }}
          transition={isRunning ? { duration: 1.2, repeat: Infinity } : { duration: 0.2 }}
          style={{
            width: 5, height: 5, borderRadius: 'var(--radius-circle)',
            background: isRunning ? 'var(--success)' : doneFlash ? 'var(--success)' : 'var(--text-dim)',
            display: 'inline-block', flexShrink: 0,
            boxShadow: isRunning ? '0 0 6px var(--success)' : 'none',
          }}
        />
        {isRunning ? 'running' : doneFlash ? 'done' : 'idle'}
      </div>

      <span style={{ opacity: 0.3 }}>/</span>
      <span className="haru-status-msgs">{activityCount} msgs</span>

      <span className="haru-status-msgs-sep" style={{ opacity: 0.3 }}>/</span>
      <span className="haru-status-repo" title={repoContextError || undefined} style={{ color: repoContextStatus === 'ready' ? 'var(--success)' : repoContextStatus === 'error' ? 'var(--error)' : repoContextStatus === 'scanning' ? 'var(--warning)' : 'var(--text-dim)' }}>
        repo {repoContextStatus}{repoContextError ? ' (hover for details)' : ''}
      </span>

      <AnimatePresence mode="wait">
        {indexError ? (
          <motion.div
            key="indexing-error"
            initial={{ opacity: 0, width: 0 }}
            animate={{ opacity: 1, width: 'auto' }}
            exit={{ opacity: 0, width: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', alignItems: 'center', gap: 8, overflow: 'hidden' }}
          >
            <span style={{ opacity: 0.3 }}>/</span>
            <span style={{ color: 'var(--error)', fontSize: FONT_SIZES.status }} title={indexError}>
              index error
            </span>
            <button
              type="button"
              onClick={() => { void startIndexing(); }}
              style={{
                background: 'var(--overlay-hover)',
                border: '1px solid var(--border)',
                borderRadius: 'var(--radius-sm)',
                color: 'var(--text-dim)',
                cursor: 'pointer',
                fontSize: FONT_SIZES.status,
                fontFamily: FONTS.mono,
                padding: '1px 6px',
              }}
            >retry</button>
          </motion.div>
        ) : isIndexing ? (
          <motion.div
            key="indexing-active"
            initial={{ opacity: 0, width: 0 }}
            animate={{ opacity: 1, width: 'auto' }}
            exit={{ opacity: 0, width: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', alignItems: 'center', gap: 8, overflow: 'hidden' }}
          >
            <span style={{ opacity: 0.3 }}>/</span>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, color: 'var(--accent)' }}>
              <span style={{ whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', maxWidth: 200 }}>
                {phaseLabel(indexPhase)}
                {activeFile ? ` · ${activeFile.split(/[/\\]/).pop()}` : ''}
              </span>
              <Loader size={3} gap={2} />
              {totalCount > 0 && (
                <>
                  <span style={{ opacity: 0.6, marginLeft: 2 }}>
                    {indexedCount}/{totalCount}
                  </span>
                  <div style={{
                    width: 60, height: 3, borderRadius: 'var(--radius-sm)',
                    background: 'var(--overlay-hover)',
                    overflow: 'hidden', marginLeft: 4,
                  }}>
                    <motion.div
                      animate={{ width: `${progressPct}%` }}
                      transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
                      style={{
                        height: '100%',
                        background: 'var(--accent)',
                        borderRadius: 'var(--radius-sm)',
                      }}
                    />
                  </div>
                  <span style={{ opacity: 0.5 }}>{progressPct}%</span>
                </>
              )}
              <button
                type="button"
                onClick={() => { void stopIndexing(); }}
                style={{
                  background: 'var(--overlay-hover)',
                  border: '1px solid var(--border)',
                  borderRadius: 'var(--radius-sm)',
                  color: 'var(--text-muted)',
                  cursor: 'pointer',
                  fontSize: FONT_SIZES.status,
                  fontFamily: FONTS.mono,
                  padding: '1px 6px',
                  marginLeft: 4,
                }}
              >stop</button>
            </div>
          </motion.div>
        ) : doneFlash ? (
          <motion.div
            key="indexing-done"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', alignItems: 'center', gap: 6 }}
          >
            <span style={{ opacity: 0.3 }}>/</span>
            <span style={{ color: 'var(--success)' }}>
              index complete · {doneFlash.filesIndexed.toLocaleString()} files · {doneFlash.symbolsIndexed.toLocaleString()} symbols · {Math.max(1, Math.round(doneFlash.durationMs / 1000))}s
            </span>
          </motion.div>
        ) : indexerDetail ? (
          <motion.div
            key="indexer-idle"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', alignItems: 'center', gap: 6 }}
          >
            <span className="haru-status-indexer-sep" style={{ opacity: 0.3 }}>/</span>
            <span className="haru-status-indexer" style={{ color: 'var(--text-muted)' }}>
              indexer {phaseLabel(indexPhase)}
            </span>
            <span className="haru-status-cached-sep" style={{ opacity: 0.3 }}>/</span>
            <span className="haru-status-cached">{indexerDetail.cached_files} cached</span>
          </motion.div>
        ) : currentDir ? (
          <motion.div
            key="indexer-start"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
            style={{ display: 'flex', alignItems: 'center', gap: 6 }}
          >
            <span style={{ opacity: 0.3 }}>/</span>
            <button
              type="button"
              onClick={() => { void startIndexing(); }}
              style={{
                background: 'var(--overlay-hover)',
                border: '1px solid var(--border)',
                borderRadius: 'var(--radius-sm)',
                color: 'var(--text-muted)',
                cursor: 'pointer',
                fontSize: 'var(--font-3xs)',
                fontFamily: FONTS.mono,
                padding: '1px 6px',
              }}
            >index</button>
          </motion.div>
        ) : null}
      </AnimatePresence>

      <EditorStatusChips />

      <div className="haru-status-right" style={{ marginLeft: 'auto', display: 'flex', gap: 8, alignItems: 'center' }}>
        <LivePreview />
        <DiagnosticsChip />
        <AgentCountChip />
        <span className="haru-status-runtime-sep" style={{ opacity: 0.3 }}>/</span>
        <span className="haru-status-runtime" aria-label={`Runtime ${isRunning ? 'active' : 'standby'}`} style={{ color: isRunning ? 'var(--success)' : 'var(--text-dim)' }}>
          runtime: {isRunning ? 'active' : 'standby'}
        </span>
        <span className="haru-status-shell-sep" style={{ opacity: 0.3 }}>/</span>
        <span className="haru-status-shell">agentic shell</span>
      </div>
    </motion.div>
  );
}

/**
 * What the FOCUSED editor pane is showing: file, language, server state, caret
 * and the mode hints. This replaces the strip that used to sit under EVERY
 * editor pane - a second status bar under a status bar - and reads the same
 * `useEditorStatus` selector that `SlidePanelViewer` reports the caret into, so
 * the footer and the pane can never name different files.
 *
 * Each element renders only when it has something to say: a `view:` tab has no
 * path and no language, and `LspStatusIndicator` returns null when the server is
 * absent or healthy (Zed's rule - absence is expressed as absence). The hints
 * describe the pane, so they come with a tab.
 */
function EditorStatusChips() {
  const status = useEditorStatus();
  const openViewTab = useStore((s) => s.openViewTab);
  const servers = useLspStore((s) => s.servers);
  const installs = useLspStore((s) => s.installs);

  if (!status.tabId) return null;

  // Recorded failures, scoped to *this* file's language — the same scoping rule
  // `useEditorStatus` applies to `serverStatuses`, and for the same reason: a
  // failure in a language the user is not looking at belongs to the language
  // servers window, not printed under this file's name.
  //
  // The languages the live channel cannot see are exactly the ones that need it.
  // `serverStatuses` is keyed on extension and only gains an entry when this
  // session attempted a start, so a `.rs` file whose server was missing before
  // the file was ever opened arrived here with no entry at all — and the chip
  // either stayed silent or said something generic that named no server.
  const ext = status.path ? extForName(status.path) : '';
  const failures = ext
    ? recordedFailures(servers, status.lspStatuses, installs).filter((f) => f.extensions.includes(ext))
    : [];

  return (
    <>
      <span style={{ opacity: 0.3 }}>/</span>
      {/* The editor group is the only shrinkable thing in the bar: it gives up
          width before the workspace chips and the right-hand group, and inside
          it the path gives up width before the caret and the hints. */}
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flex: '0 1 auto', minWidth: 0, overflow: 'hidden' }}>
        {status.path && (
          <>
            <span
              title={status.isDirty ? `${status.path} - unsaved changes` : status.path}
              style={{
                fontFamily: FONTS.mono, minWidth: 0, overflow: 'hidden',
                textOverflow: 'ellipsis', whiteSpace: 'nowrap', flexShrink: 1,
              }}
            >
              {status.displayName}
            </span>
            {status.isDirty && (
              <span style={{ color: 'var(--accent)', display: 'inline-flex', alignItems: 'center', gap: 4, flexShrink: 0, fontSize: FONT_SIZES.status }}>
                <span style={{ width: 5, height: 5, borderRadius: 'var(--radius-circle)', background: 'var(--accent)', display: 'inline-block' }} />
                modified
              </span>
            )}
          </>
        )}

        {status.language && (
          <>
            <span className="haru-status-chip haru-status-language" style={{ color: 'var(--accent)', fontSize: FONT_SIZES.status, flexShrink: 0 }}>
              {status.language.label}
            </span>
            <LspStatusIndicator
              statuses={status.lspStatuses}
              failures={failures}
              onShowError={() => openViewTab('view:lsp-errors', 'Language servers')}
            />
          </>
        )}

        {status.cursor && (
          <span className="haru-status-cursor" style={{ flexShrink: 0 }}>
            Ln {status.cursor.line}, Col {status.cursor.column}
          </span>
        )}

        {/* Hints shrink before anything else does, and each one comes only with
            the surface it acts on: Ctrl+W closes any tab, Ctrl+S is registered
            by the editor surface itself. */}
        <span className="haru-status-hints">
          <span style={{ flexShrink: 0 }}><kbd className="haru-kbd">Ctrl+W</kbd> close</span>
          {status.language && (
            <span style={{ flexShrink: 0 }}><kbd className="haru-kbd">Ctrl+S</kbd> save</span>
          )}
        </span>
      </div>
    </>
  );
}

/**
 * Workspace-wide error/warning count, Zed-style: a status bar indicator that
 * exists independently of whether the Problems panel is open. Clicking opens
 * the bottom dock's Problems tab. Listens for the backend's `diagnostics-updated`
 * push event (see `DiagnosticsPanel.tsx`) rather than polling.
 */
function DiagnosticsChip() {
  const [summary, setSummary] = useState<DiagnosticSummary | null>(null);
  const setBottomDockTab = useStore((s) => s.setBottomDockTab);
  const setTerminalVisible = useStore((s) => s.setTerminalVisible);

  useEffect(() => {
    let debounceTimer: ReturnType<typeof setTimeout> | null = null;
    const fetchSummary = () => { void getDiagnosticSummary().then(setSummary).catch(() => {}); };
    fetchSummary();
    let unlisten: (() => void) | undefined;
    listen('diagnostics-updated', () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      debounceTimer = setTimeout(fetchSummary, 80);
    }).then((fn) => { unlisten = fn; }).catch(() => {});
    return () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      unlisten?.();
    };
  }, []);

  if (!summary) return null;
  const { error_count, warning_count } = summary;
  const clean = error_count === 0 && warning_count === 0;

  return (
    <button
      type="button"
      className="haru-status-chip"
      aria-label={
        clean
          ? 'No problems in workspace'
          : `${error_count} error(s), ${warning_count} warning(s) - open Problems`
      }
      title={clean ? 'No problems in workspace' : `${error_count} error(s), ${warning_count} warning(s) - open Problems`}
      onClick={() => { setBottomDockTab('problems'); setTerminalVisible(true); }}
      style={{ display: 'flex', alignItems: 'center', gap: 6, color: clean ? 'var(--text-dim)' : undefined }}
    >
      {clean ? (
        <PhosphorIcon icon={CheckmarkCircle02Icon} size={12} strokeWidth={1.5} color="currentColor" />
      ) : (
        <>
          {error_count > 0 && (
            <span style={{ display: 'flex', alignItems: 'center', gap: 3, color: 'var(--error)' }}>
              <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.5} color="currentColor" />
              {error_count}
            </span>
          )}
          {warning_count > 0 && (
            <span style={{ display: 'flex', alignItems: 'center', gap: 3, color: 'var(--warning)' }}>
              <PhosphorIcon icon={Alert02Icon} size={12} strokeWidth={1.5} color="currentColor" />
              {warning_count}
            </span>
          )}
        </>
      )}
    </button>
  );
}

function AgentCountChip() {
  const projectPath = useHaruStore((s) => s.currentProject?.path) ?? '';
  // Durable `Running` rows rehydrated from SQLite are history, not live work.
  // Counting them here re-created the "1 agent" claim the Agents console just
  // stopped making, and made the chip a misleading entry point.
  const running = useAgentRunStore(
    (s) =>
      s.runs.filter((r) => isConfirmedLiveRun(r) && runMatchesProject(r.dir, projectPath)).length +
      s.dags.filter((d) => (d.status === 'running' || d.status === 'pending') && runMatchesProject(d.dir, projectPath)).length,
  );
  const openViewTab = useStore((s) => s.openViewTab);
  if (running === 0) return null;
  return (
    <button
      type="button"
      className="haru-status-chip active"
      title="Crew - spawn & orchestrate"
      aria-label={`${running} crew member${running !== 1 ? 's' : ''} running - open Crew`}
      onClick={() => { openViewTab('agents', 'Crew'); }}
      style={{ color: 'var(--accent)' }}
    >
      <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.5} color="currentColor" />
      {running} crew
    </button>
  );
}

export default memo(BottomStatus);
