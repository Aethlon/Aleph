// Status-strip language-server indicator.
//
// Renders *nothing* when there is nothing to report - the whole point. HARU's
// strip previously always drew an `LSP ?`/`LSP ?` chip, so a project with no
// language server and a project whose server had crashed looked identical: a
// permanently greyed circle. Zed's rule (`lsp_button.rs:1386-1390`) is the
// model - return a hidden element when there is no server and nothing to say.
//
// Absence is expressed as absence.
//
// Two sources now, not one. `statuses` is what this session saw happen; the
// `failures` are what the backend has on record per *language*, which is the only
// channel that covers a server that failed for a language nobody opened a file of.
// Without the second, the chip said "unable to install" for a language with no
// entry anywhere and the window it opened could not say why - the reported bug.
// With it, the chip names the server and the backend's own sentence.

import { memo } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningIcon as Alert01Icon,
  StackIcon as ServerStack01Icon,
} from '@phosphor-icons/react';
import { indicatorFromStatuses, type LspIndicator } from '../../lib/lsp/statusModel';
import {
  failuresWithoutStatus,
  indicatorForFailures,
  recordedFailures,
  type LspRecordedFailure,
} from '../../lib/lsp/failures';
import { supportForLanguage } from '../../lib/lsp/support';
import { useLspStore, type LspServerStatus } from '../../lib/lsp/lspStore';
import { useStore } from '../../store';
import { Loader } from '../../packages/motion';

/** tone ? colour token. Only theme tokens; no literal colours. */
const TONE_COLOR: Record<LspIndicator['tone'], string> = {
  working: 'var(--accent)',
  ok: 'var(--success)',
  warn: 'var(--warning)',
  error: 'var(--error)',
};

/**
 * Build the indicator from the store's statuses.
 *
 * Server names come from the support table rather than being passed in, so the
 * strip says `pyright-langserver` instead of `python` — the binary is what the
 * user would type to fix it.
 *
 * `failures` are the backend's recorded ones. They only *add* to what the
 * statuses already say, and never replace it: a language with a live entry is
 * printed by the statuses (with its stderr behind it), and a recorded failure for
 * a language the statuses cannot see is what is left. Merging rather than
 * overriding is what stops one failure being announced twice.
 */
export function deriveIndicator(
  statuses: Iterable<LspServerStatus>,
  failures: readonly LspRecordedFailure[] = [],
): LspIndicator | null {
  // Materialised once, and read twice below. A caller that passes
  // `serverStatuses.values()` — a one-shot iterator — would otherwise have it
  // drained by the name-collection loop and hand an empty list to the model, which
  // renders as "nothing to report". Two reads of one argument is a trap worth
  // closing here rather than at every call site.
  const list = [...statuses];
  const serverNames: Record<string, string> = {};
  const logs: Record<string, string[]> = {};
  for (const st of list) {
    const id = st.languageId || st.extension;
    const support = supportForLanguage(id);
    if (support) serverNames[id] = support.command;
    if (st.log?.length) logs[id] = [...(logs[id] ?? []), ...st.log];
  }
  const live = indicatorFromStatuses(list, { serverNames, logs });
  // Failures the live channel structurally cannot show. Filtered *before* they
  // reach the indicator: a recorded failure for a language that does have a live
  // entry is the same event announced twice, and `oneStatusPerLanguage` exists
  // precisely because that duplication has been reported before.
  const unseen = indicatorForFailures(failuresWithoutStatus(failures));
  // A real failure outranks a download or a warning in another language — that is
  // the existing precedence in `indicatorFor`, and it applies to this channel
  // too. A live failure still wins over a recorded one for the same language,
  // because it is the one this session watched happen.
  if (unseen && (!live || live.tone !== 'error')) return unseen;
  return live;
}

export interface LspStatusIndicatorProps {
  statuses: Iterable<LspServerStatus>;
  /**
   * The backend's recorded failures, from `./failures`. Optional so a caller that
   * only has the live picture (the per-file strip in the footer) can pass nothing
   * and get exactly the previous behaviour.
   */
  failures?: readonly LspRecordedFailure[];
  /** Opens the error text. Required for `actionable` indicators to do anything. */
  onShowError?: () => void;
}

/**
 * The indicator chip. Returns `null` when `deriveIndicator` does - the caller
 * renders no LSP element at all in that case.
 */
function LspStatusIndicator({ statuses, failures, onShowError }: LspStatusIndicatorProps) {
  const indicator = deriveIndicator(statuses, failures);

  // Nothing to report: no element, no wrapper, no reserved space. This is the
  // rule the whole indicator exists to satisfy.
  if (!indicator) return null;

  const color = TONE_COLOR[indicator.tone];
  const Icon = indicator.tone === 'error' ? Alert01Icon : ServerStack01Icon;
  // "Actionable" describes the failure, not the chip: without a handler the
  // click would do nothing, so the control is disabled rather than promising an
  // interaction it cannot deliver.
  const interactive = indicator.actionable && !!onShowError;

  return (
    <button
      type="button"
      // Only actionable indicators are a button. A chip the user can click but
      // that does nothing is worse than a non-interactive one.
      onClick={interactive ? onShowError : undefined}
      disabled={!interactive}
      aria-live="polite"
      title={indicator.message}
      aria-label={indicator.message}
      data-lsp-tone={indicator.tone}
      data-testid="lsp-status-indicator"
      style={{
        display: 'inline-flex', alignItems: 'center', gap: 5,
        padding: '1px 6px', borderRadius: 3, flexShrink: 0,
        border: 'none',
        font: 'inherit', fontSize: 'var(--font-3xs)',
        color,
        cursor: interactive ? 'pointer' : 'default',
        background: 'transparent',
        transition: 'background 0.15s ease',
      }}
      onMouseEnter={(e) => {
        if (interactive) e.currentTarget.style.background = 'var(--overlay-hover)';
      }}
      onMouseLeave={(e) => {
        e.currentTarget.style.background = 'transparent';
      }}
    >
      {indicator.tone === 'working' ? (
        // A running server is ProgressDots, never a spinner or a glyph.
        <Loader size={3} gap={2} style={{ color }} />
      ) : (
        <PhosphorIcon icon={Icon} size={11} strokeWidth={1.6} color="currentColor" />
      )}
      <span>{indicator.label}</span>
    </button>
  );
}

export default memo(LspStatusIndicator);

/**
 * The store-connected form, for the status strip.
 *
 * Split from the presentational component so the subscription is unconditional
 * and the strip stays a one-liner: a caller that rendered
 * `useLspStore(s => s.serverStatuses)` inline inside a `{cond && ...}` branch
 * would be calling a hook conditionally.
 *
 * Reads the recorded failures alongside the statuses, which is what lets the chip
 * say *why* for a language this session never started — and, just as important,
 * keeps rendering nothing when the backend has nothing on record.
 */
function LspStatusStripItem() {
  const serverStatuses = useLspStore((s) => s.serverStatuses);
  const servers = useLspStore((s) => s.servers);
  const installs = useLspStore((s) => s.installs);
  const openViewTab = useStore((s) => s.openViewTab);
  const failures = recordedFailures(servers, serverStatuses.values(), installs);
  return (
    <LspStatusIndicator
      statuses={serverStatuses.values()}
      failures={failures}
      onShowError={() => openViewTab('view:lsp-errors', 'Language servers')}
    />
  );
}

export { LspStatusStripItem };
