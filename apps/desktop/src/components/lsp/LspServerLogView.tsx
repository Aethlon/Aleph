// The full text behind "Click to show error".
//
// Zed opens a real editor buffer for this (`activity_indicator.rs:596-598` ?
// `show_error_message`) with the server's stderr in it
// (`lsp_store.rs:676-680`). The habit is right: a one-line chip that says
// something went wrong, with the actual reason one click away, is debuggable. A
// chip that swallows the reason is not.
//
// Read-only by construction - this is a log, not a document. There is no save
// path and no cursor, so nothing can accidentally edit the evidence.
//
// It is also the one place the requirement lines are listed, which is why it had
// to stop reprinting them as claims: `requires java: a JDK must be on PATH`
// printed under a failure that already said it, on a machine that had one.

import { memo } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  CopyIcon as Copy01Icon,
  WarningIcon as Alert01Icon,
} from '@phosphor-icons/react';
import type { LspServerStatus } from '../../lib/lsp/lspStore';
import { prerequisiteProbe, supportForLanguage } from '../../lib/lsp/support';
import { oneStatusPerLanguage } from '../../lib/lsp/statusModel';
import type { LspInstallPhase } from '../../lib/lsp/autoInstall';

export interface LspServerLogViewProps {
  statuses: Iterable<LspServerStatus>;
  /** Copy the assembled text to the clipboard. */
  onCopy?: (text: string) => void;
}

/**
 * What a probe established about one prerequisite binary — and, just as
 * importantly, what it did not.
 *
 * The line used to be `requires java: eclipse.jdt.ls is a Java application - a
 * JDK (17 or newer) must be on PATH first`, printed directly under a failure
 * that already said the same sentence. It read as a claim that the JDK was
 * missing, on a machine with JDK 17 installed. So the sentence is gone and only
 * the checked fact stays: found (with the path and, when the binary cooperated,
 * its version), not found, or not checked — which is the honest word for a
 * binary HARU never looked for.
 */
function prerequisiteFact(binary: string): string {
  const probe = prerequisiteProbe(binary);
  if (!probe) return 'not checked';
  if (!probe.found) return 'not found on PATH';
  return probe.version ? `found at ${probe.path} (${probe.version})` : `found at ${probe.path}`;
}

/** One server's block: name, the failure reason, then its stderr. */
function serverBlock(st: LspServerStatus): string[] {
  const support = supportForLanguage(st.languageId || st.extension);
  const name = support?.command || st.languageId || st.extension;
  const lines: string[] = [`${name} (${st.languageId || st.extension})`];

  if (st.error) lines.push(`  ${st.error}`);
  else if (st.status === 'stopped') lines.push('  stopped');
  else if (st.status === 'running') lines.push('  running');
  else if (st.status === 'restarting') lines.push('  restarting (waiting to retry)');
  else lines.push('  starting');

  // Kept even when satisfied. This used to be a catalogue *claim* ("a JDK must
  // be on PATH"), which is what made it read as part of the fault report. As a
  // checked fact (`found at … 17.0.10`) it answers the question the user
  // actually has next — "is my Java fine?" — with a yes. Hide it only when
  // the binary is genuinely absent, where it belongs in the list of blockers.
  for (const p of support?.prerequisites ?? []) {
    lines.push(`  requires ${p.binary}: ${prerequisiteFact(p.binary)}`);
  }
  // The install lifecycle first: a download in flight is why the start above
  // failed, and its own log is the only place the phases are recorded. Reading
  // the server's stderr without it gives a bare "program not found" and no
  // explanation of what HARU was doing about it.
  if (st.install) {
    const label = installPhaseLabel(st.install.phase, st.install.version);
    lines.push(`  install: ${label}`);
    // The explanation is frequently already the whole of `st.error` above (the
    // "no managed download, no package-manager install" notes). Printing it a
    // second time as an indented log line made one sentence look like two
    // separate complaints, so a line already accounted for is dropped.
    const alreadySaid = (st.error ?? '').toLowerCase();
    for (const line of st.install.log) {
      if (alreadySaid.includes(line.toLowerCase())) continue;
      lines.push(`    ${line}`);
    }
  }
  if (st.log?.length) {
    lines.push('  --- server output ---');
    for (const l of st.log) lines.push(`  ${l}`);
  }
  return lines;
}

/** The phase, in words a person can act on rather than as a wire enum. */
function installPhaseLabel(phase: LspInstallPhase, version: string | null): string {
  const v = version ? ` ${version}` : '';
  switch (phase) {
    case 'CheckingForUpdate': return `checking for an update${v}`;
    case 'Downloading': return `downloading${v}`;
    case 'Installing': return `installing${v}`;
    case 'Ready': return `ready${v}`;
    case 'Failed': return `failed${v}`;
    case 'NotInstalled': return 'not installed';
    default: return 'idle';
  }
}

/**
 * Only the servers with something to say: failed, running with a non-empty
 * stderr tail, or carrying an install lifecycle that is not merely settled.
 * A healthy silent server with a finished download contributes nothing.
 *
 * Exported because `LspErrorPanel` has to decide the same thing to choose between
 * the log and its own empty state — a window that renders "No language server has
 * reported a problem." underneath a list of real failures is worse than either
 * one alone.
 */
export function interestingStatuses(statuses: Iterable<LspServerStatus>): LspServerStatus[] {
  return [...statuses].filter(
    (st) =>
      st.status === 'error' ||
      (st.log?.length ?? 0) > 0 ||
      (!!st.install && st.install.phase !== 'Ready' && st.install.phase !== 'Idle'),
  );
}

function LspServerLogView({ statuses, onCopy }: LspServerLogViewProps) {
  // One row per *language*, not per entry. `serverStatuses` is keyed on file
  // extension, so a project with both `.yaml` and `.yml` (or `.json`/`.jsonc`,
  // `.md`/`.mdx`) produces two entries for one server — and since each block is
  // headed by the language id, the two blocks are byte-identical. That showed up
  // as the same yaml/json/markdown message printed twice with a header count of
  // 7 for 3 broken servers.
  const rows = oneStatusPerLanguage(interestingStatuses(statuses));
  const text = rows.flatMap(serverBlock).join('\n');

  if (rows.length === 0) {
    return (
      <div style={{ padding: '8px 12px', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
        No language server has reported a problem.
      </div>
    );
  }

  return (
    <div
      data-testid="lsp-server-log"
      style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}
    >
      <div
        style={{
          display: 'flex', alignItems: 'center', gap: 6,
          padding: '5px 12px', flexShrink: 0,
          fontSize: 'var(--font-3xs)', color: 'var(--text-dim)',
        }}
      >
        <PhosphorIcon icon={Alert01Icon} size={12} strokeWidth={1.6} color="currentColor" />
        <span style={{ flex: 1 }}>
          {/* Only "reported a problem" when something did. A download in flight
              is activity, not breakage, and labelling it as a problem is the
              nag the status model exists to avoid. */}
          {rows.some((st) => st.status === 'error' || st.install?.phase === 'Failed')
            ? `${rows.length} language server${rows.length === 1 ? '' : 's'} reported a problem`
            : 'Language server activity'}
        </span>
        {onCopy && (
          <button
            type="button"
            onClick={() => onCopy(text)}
            title="Copy the full report"
            aria-label="Copy the full report"
            style={{
              display: 'inline-flex', alignItems: 'center', gap: 4,
              padding: '1px 6px', borderRadius: 'var(--radius-sm)',
              border: 'none', background: 'transparent',
              color: 'var(--text-muted)', cursor: 'pointer',
              font: 'inherit', fontSize: 'var(--font-3xs)',
              transition: 'background 0.12s ease',
            }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-muted)'; }}
          >
            <PhosphorIcon icon={Copy01Icon} size={11} strokeWidth={1.6} color="currentColor" />
            Copy
          </button>
        )}
      </div>
      {/* `aria-readonly` rather than a `readOnly` attribute: <pre> has no
          readonly state, and the read-only-ness here is the point - this is
          evidence, not a document. There is no save path and no caret. */}
      <pre
        aria-readonly="true"
        aria-label="Language server error output"
        style={{
          flex: 1, minHeight: 0, margin: 0,
          padding: '6px 12px', overflow: 'auto',
          fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)', lineHeight: 1.55,
          color: 'var(--text-muted)',
          whiteSpace: 'pre-wrap', wordBreak: 'break-word',
        }}
      >
        {text}
      </pre>
    </div>
  );
}

export default memo(LspServerLogView);
