// The IDE terminal's first-mount bootstrap and its compact labels.
//
// Both were regressions rather than missing polish:
//   * restoreTerminalTabs is async. The old effect read `restoringRef.current`
//     and bailed on the render that ran while the database read was in flight;
//     when the read finished with zero tabs nothing re-ran the effect, so the
//     panel sat on "No open terminals" forever.
//   * the toolbar put a 60-character cwd in a flex-shrink:0 label, which
//     squeezed the tab strip to 0px at common dock widths.
import { describe, it, expect } from 'vitest';
import {
  compactCwd,
  shellDisplayName,
  shouldBootstrapTerminal,
  type TerminalBootstrapState,
} from '../terminalChrome';

const base: TerminalBootstrapState = {
  visibleTabs: 0,
  currentDir: 'C:\\work\\haru',
  isActive: true,
  restoring: false,
  autoCreatedFor: '',
};

describe('shouldBootstrapTerminal', () => {
  it('opens the first shell once restore has settled for a project with no tabs', () => {
    expect(shouldBootstrapTerminal(base)).toBe(true);
  });

  it('waits while the restore read is still in flight', () => {
    expect(shouldBootstrapTerminal({ ...base, restoring: true })).toBe(false);
  });

  it('re-evaluates after restore settles (the bug that left an empty panel)', () => {
    const during = shouldBootstrapTerminal({ ...base, restoring: true });
    const after = shouldBootstrapTerminal({ ...base, restoring: false });
    expect(during).toBe(false);
    expect(after).toBe(true);
  });

  it('never bootstraps twice for the same directory', () => {
    expect(shouldBootstrapTerminal({ ...base, autoCreatedFor: base.currentDir })).toBe(false);
  });

  it('does not spawn a shell for a collapsed panel', () => {
    expect(shouldBootstrapTerminal({ ...base, isActive: false })).toBe(false);
  });

  it('does not spawn when the project has no directory yet', () => {
    expect(shouldBootstrapTerminal({ ...base, currentDir: '' })).toBe(false);
  });

  it('does not spawn when a tab already exists', () => {
    expect(shouldBootstrapTerminal({ ...base, visibleTabs: 2 })).toBe(false);
  });
});

describe('compactCwd', () => {
  it('keeps short paths intact', () => {
    expect(compactCwd('C:\\work')).toBe('C:\\work');
  });

  it('keeps the last two segments of a deep windows path', () => {
    expect(compactCwd('C:\\Users\\me\\Desktop\\HARU')).toBe('…\\Desktop\\HARU');
  });

  it('uses the posix separator on posix paths', () => {
    expect(compactCwd('/home/me/src/haru')).toBe('…/src/haru');
  });

  it('returns an empty label for no path', () => {
    expect(compactCwd(undefined)).toBe('');
  });
});

describe('shellDisplayName', () => {
  it('drops a windows path and the exe suffix', () => {
    expect(shellDisplayName('C:\\Program Files\\PowerShell\\7\\pwsh.exe')).toBe('pwsh');
  });

  it('keeps a bare profile name', () => {
    expect(shellDisplayName('bash')).toBe('bash');
  });

  it('returns empty for a missing profile', () => {
    expect(shellDisplayName(undefined)).toBe('');
  });
});
