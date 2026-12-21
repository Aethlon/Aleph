// Language-server error panel: the body behind "Click to show error".
//
// Zed opens the full failure text in its own buffer
// (`activity_indicator.rs:596-598` ? `show_error_message`, content from
// `lsp_store.rs:676-680`). HARU has a centre tab, so the equivalent is a
// `view:lsp-errors` tab rather than a floating card - same rule as the rest of
// the shell (a preview card belongs in a panel, never floating mid-screen).
//
// It is two lists, and they are two lists because they answer two questions:
//
//  * **this session** - `serverStatuses`, keyed on file extension, with the
//    stderr tail behind each entry. `LspServerLogView` prints it, unchanged.
//  * **on record** - `lsp_list_servers`'s `last_error`, keyed on language, for
//    every language the backend has a reason for. That includes languages this
//    session never reached: a server whose binary was missing for a language
//    nobody opened a file of has no extension entry here at all, which is why
//    this window used to open to nothing at all for exactly the failure the user
//    clicked the chip to investigate.
//
// A language with a live entry is printed once, by the log. The recorded list is
// filtered to the languages the log cannot show, because one failure rendered
// twice is how this panel learned to count rows per language.

import { memo, useMemo, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningIcon as Alert01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  StackIcon as ServerStack01Icon,
} from '@phosphor-icons/react';
import { useLspStore } from '../../lib/lsp/lspStore';
import { getLanguageRegistry } from '../../lib/lsp/languages';
import { getLspClient } from '../../lib/lsp/lspClient';
import {
  failuresWithoutStatus,
  failureTimeLabel,
  LSP_FAILURE_ORIGIN_LABEL,
  recordedFailures,
  type LspRecordedFailure,
} from '../../lib/lsp/failures';
import LspServerLogView, { interestingStatuses } from './LspServerLogView';
import { Loader } from '../../packages/motion';

export interface LspErrorPanelProps {
  /** Restarts every failed/stopped server. */
  onRestart?: () => void;
}

const EASE_SMOOTH = { duration: 0.18, ease: [0.16, 1, 0.3, 1] as const };

/**
 * Why a recorded failure with no restart target cannot be restarted, stated
 * instead of offering a button that cannot work.
 */
function noRestartReason(serverName: string): string {
  return (
    `Aleph has no server configuration to start ${serverName} from here — open a file of that ` +
    'language, or restart it from Settings → Language servers.'
  );
}

/**
 * Whether `startServer(ext)` can do anything at all.
 *
 * `LspClient.startServer` resolves the extension through the language registry
 * and rejects when nothing is registered for it ("No LSP config found for
 * extension: …"), so an extension the registry does not know is not a restart
 * target however many the backend's row lists. Asking here means the answer is
 * the honest one — and it is asked at the moment the row renders, which is after
 * `client.init` has filled the registry, rather than at some earlier moment when
 * the answer would have been "not yet" for everything.
 */
function canStart(ext: string): boolean {
  if (!ext) return false;
  try {
    return !!getLanguageRegistry().getConfigForExtension(ext);
  } catch {
    return false;
  }
}

function LspErrorPanel({ onRestart }: LspErrorPanelProps) {
  const statuses = useLspStore((s) => s.serverStatuses);
  const servers = useLspStore((s) => s.servers);
  const installs = useLspStore((s) => s.installs);
  const startServer = useLspStore((s) => s.startServer);
  // Subscribed even though it is only read further down: the probe resolves
  // after init, and without this the `requires java: …` lines would keep saying
  // "not checked" until something unrelated re-rendered the panel.
  useLspStore((s) => s.prerequisiteProbes);
  const rows = useMemo(
    () => recordedFailures(servers, statuses.values(), installs),
    [servers, statuses, installs],
  );
  // Only what the log view below cannot show. A language with a live entry is
  // already printed there, in full, with its stderr.
  const unlisted = useMemo(() => failuresWithoutStatus(rows), [rows]);
  const [busy, setBusy] = useState(false);

  // Every extension a restart should try, from both lists, deduped: one server
  // serves `.yaml` and `.yml`, and asking for each is asking twice.
  const restartTargets = useMemo(() => {
    const targets = new Set<string>();
    for (const st of statuses.values()) {
      if (!st.running && st.extension) targets.add(st.extension);
    }
    for (const failure of rows) {
      if (canStart(failure.restartExtension)) targets.add(failure.restartExtension);
    }
    return [...targets];
  }, [statuses, rows]);

  const canRestart = restartTargets.length > 0;

  /**
   * Restart through the store rather than the client.
   *
   * The store's `startServer` is the client call plus the bookkeeping that makes
   * the outcome visible: the reason lands in `serverStatuses` *and* in the
   * backend's own record, so a restart that fails again replaces the sentence on
   * screen instead of leaving the one the user just clicked on. Going straight to
   * the client (as this did) threw the reason away on the floor.
   */
  const restart = async (extensions: readonly string[]) => {
    if (extensions.length === 0) return;
    setBusy(true);
    // An edit to `~/.haru/lsp.json` or the project's `.haru/lsp.json` made by
    // the user (or the agent) is only useful if the registry is re-read before
    // the next start. This is the "install then configure" finish line.
    try {
      await getLspClient().refreshConfigs();
    } catch {
      // A stale registry can still restart what was already registered.
    }
    for (const ext of extensions) {
      try {
        await startServer(ext);
      } catch {
        // The failure is already recorded in the store with its reason, and the
        // log below shows it. Swallowing here keeps one bad language from
        // blocking the restart of the next.
      }
    }
    setBusy(false);
    onRestart?.();
  };

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={EASE_SMOOTH}
      data-testid="lsp-error-panel"
      style={{
        display: 'flex', flexDirection: 'column',
        height: '100%', minHeight: 0,
        background: 'var(--bg-base)',
      }}
    >
      <div
        style={{
          display: 'flex', alignItems: 'center', gap: 6,
          padding: '6px 12px', flexShrink: 0,
          borderBottom: '1px solid var(--border-subtle)',
        }}
      >
        <PhosphorIcon icon={ServerStack01Icon} size={13} strokeWidth={1.6} color="var(--text-dim)" />
        <span style={{ flex: 1, fontSize: 'var(--font-2xs)', color: 'var(--text-main)' }}>Language servers</span>
        {canRestart && (
          <button
            type="button"
            onClick={() => void restart(restartTargets)}
            disabled={busy}
            title="Reload the LSP config and restart the language servers that are not running"
            aria-label="Restart the language servers that are not running"
            style={{
              display: 'inline-flex', alignItems: 'center', gap: 5,
              padding: '2px 8px', borderRadius: 'var(--radius-sm)',
              border: 'none', background: 'var(--overlay-hover)',
              color: 'var(--text-main)', cursor: busy ? 'default' : 'pointer',
              font: 'inherit', fontSize: 'var(--font-2xs)',
              opacity: busy ? 0.6 : 1,
              transition: 'background 0.12s ease',
            }}
            onMouseEnter={(e) => { if (!busy) e.currentTarget.style.background = 'var(--overlay-active)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; }}
          >
            {busy ? <Loader size={3} /> : <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />}
            Restart
          </button>
        )}
      </div>

      <div style={{ flex: 1, minHeight: 0, overflow: 'auto' }}>
        {unlisted.length > 0 && (
          <div data-testid="lsp-recorded-failures" style={{ display: 'flex', flexDirection: 'column', gap: 8, padding: '8px 12px' }}>
            {unlisted.map((failure) => (
              <FailureRow
                key={failure.languageId}
                failure={failure}
                // Decided here rather than stored, so the row cannot offer a
                // restart the client would reject with "No LSP config found".
                restartable={canStart(failure.restartExtension)}
                busy={busy}
                onRestart={() => void restart([failure.restartExtension])}
              />
            ))}
          </div>
        )}

        {unlisted.length > 0 || interestingStatuses(statuses.values()).length > 0 ? (
          <LspServerLogView
            statuses={statuses.values()}
            onCopy={(text) => {
              void navigator.clipboard?.writeText(text).catch(() => {});
            }}
          />
        ) : (
          // Explicit about *why* it is empty. "No language server has reported a
          // problem" read as "there is nothing wrong" when the truth was "HARU
          // has not recorded a failure for any language, and a failure appears
          // here the moment one is recorded" — which is a fact about the window,
          // not about the project, and one the user cannot infer.
          <div
            data-testid="lsp-error-empty"
            style={{
              display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center',
              gap: 8, padding: '32px 24px', textAlign: 'center',
            }}
          >
            <PhosphorIcon icon={Alert01Icon} size={18} strokeWidth={1.5} color="var(--text-dim)" />
            <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
              No language server has failed.
            </span>
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', maxWidth: 420, lineHeight: 1.55 }}>
              Aleph records why a server fails to start or install and keeps the reason until the server
              runs again — including for a language with no file open. Anything recorded shows up here.
            </span>
          </div>
        )}
      </div>
    </motion.div>
  );
}

/**
 * One recorded failure, with the five things that make it actionable.
 *
 * Language and binary name (which is the command the user would type), the
 * backend's own sentence verbatim, when it happened, and where it came from —
 * a start, a crash or an install are three different problems with three
 * different fixes, and a sentence without that word cannot be acted on.
 */
function FailureRow({ failure, restartable, busy, onRestart }: {
  failure: LspRecordedFailure;
  restartable: boolean;
  busy: boolean;
  onRestart: () => void;
}) {
  return (
    <div
      data-testid="lsp-failure-row"
      data-language={failure.languageId}
      data-origin={failure.origin}
      style={{
        display: 'flex', alignItems: 'flex-start', gap: 8,
        padding: '8px 10px', borderRadius: 'var(--radius-sm)',
        background: 'var(--bg-surface)',
        boxShadow: 'var(--dock-ring)',
      }}
    >
      <PhosphorIcon
        icon={Alert01Icon}
        size={13}
        strokeWidth={1.5}
        color="var(--error)"
        style={{ flexShrink: 0, marginTop: 2 }}
      />
      <div style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 3 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          <span style={{ fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-main)' }}>
            {failure.serverName}
          </span>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>{failure.languageId}</span>
          {/* Where it came from. A start, a crash and an install are three
              different problems; "it failed" does not tell the user which one
              they are looking at. */}
          <span
            style={{
              fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', letterSpacing: '0.04em',
              padding: '0 5px', borderRadius: 'var(--radius-pill)',
              background: 'color-mix(in srgb, var(--error) 12%, transparent)',
              color: 'var(--error)',
            }}
          >
            {LSP_FAILURE_ORIGIN_LABEL[failure.origin]}
          </span>
          <span
            style={{
              fontSize: 'var(--font-3xs)', color: 'var(--text-dim)',
              marginLeft: 'auto', whiteSpace: 'nowrap',
            }}
          >
            {failureTimeLabel(failure.at)}
          </span>
        </div>
        {/* Verbatim, and whitespace-preserving: the backend appends the server's
            own output after "Its output was:", and that output is the only place
            the real reason is written. */}
        <div
          data-testid="lsp-failure-message"
          style={{
            fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)',
            color: 'var(--error)', lineHeight: 1.5,
            whiteSpace: 'pre-wrap', wordBreak: 'break-word',
          }}
        >
          {failure.message}
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          {restartable ? (
            <button
              type="button"
              onClick={onRestart}
              disabled={busy}
              title={`Start ${failure.serverName} again`}
              aria-label={`Start ${failure.serverName} again`}
              style={{
                display: 'inline-flex', alignItems: 'center', gap: 4,
                padding: '1px 7px', borderRadius: 'var(--radius-sm)', border: 'none',
                background: 'var(--overlay-hover)', color: 'var(--text-main)',
                font: 'inherit', fontSize: 'var(--font-3xs)',
                cursor: busy ? 'default' : 'pointer', opacity: busy ? 0.6 : 1,
                transition: 'background 0.12s ease',
              }}
              onMouseEnter={(e) => { if (!busy) e.currentTarget.style.background = 'var(--overlay-active)'; }}
              onMouseLeave={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; }}
            >
              {busy ? <Loader size={3} /> : <PhosphorIcon icon={Refresh01Icon} size={10} strokeWidth={1.6} color="currentColor" />}
              Restart
            </button>
          ) : (
            // Honest rather than dead: a button that cannot work is worse than
              // the sentence explaining why it is not offered.
              <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
                {noRestartReason(failure.serverName)}
              </span>
          )}
        </div>
      </div>
    </div>
  );
}

export default memo(LspErrorPanel);