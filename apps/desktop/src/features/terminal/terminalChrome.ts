// Pure presentation / bootstrap decisions for the IDE terminal panel.
//
// Kept out of `TerminalPanel.tsx` so the two rules that were actually wrong can
// be asserted without mounting xterm: the first-mount bootstrap gate (restore is
// async, so "not restoring" is a state, not a ref the effect never re-reads) and
// the compact path label the toolbar shows instead of a 60-character path.

/** Last `keep` path segments, with a leading ellipsis when anything was dropped.
 *  The full path stays in the tooltip; the strip needs a label, not a paragraph. */
export function compactCwd(path: string | undefined, keep = 2): string {
  if (!path) return '';
  const sep = path.includes('\\') ? '\\' : '/';
  const parts = path.split(/[\\/]/).filter(Boolean);
  if (parts.length <= keep) return path;
  return `${sep === '\\' ? '…\\' : '…/'}${parts.slice(-keep).join(sep)}`;
}

/** The executable name of a shell profile (`pwsh.exe`, `bash`, …). */
export function shellDisplayName(shell: string | undefined): string {
  if (!shell) return '';
  const last = shell.replace(/\\/g, '/').split('/').pop() ?? shell;
  return last.replace(/\.exe$/i, '');
}

export interface TerminalBootstrapState {
  /** Tabs currently visible for the active project. */
  visibleTabs: number;
  currentDir: string;
  /** The panel's `isActive` prop; `false` means it is collapsed/hidden. */
  isActive?: boolean;
  /** A tab-restore read is still in flight. */
  restoring: boolean;
  /** The directory a bootstrap was last ATTEMPTED for. */
  autoCreatedFor: string;
}

/**
 * Whether the panel should open its one bootstrap shell now.
 *
 * `restoring` is deliberately a parameter: the effect this guards used to read
 * a ref that flipped to `false` without a re-render, so a project with no saved
 * terminals never got a shell at all.
 */
export function shouldBootstrapTerminal(state: TerminalBootstrapState): boolean {
  return (
    state.visibleTabs === 0 &&
    Boolean(state.currentDir) &&
    state.isActive !== false &&
    !state.restoring &&
    state.autoCreatedFor !== state.currentDir
  );
}
