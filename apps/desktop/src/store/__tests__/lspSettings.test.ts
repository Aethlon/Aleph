/**
 * The `lspAutoInstall` setting: default, per-project scope, persistence.
 *
 * Two properties are load-bearing and neither is visible in the code:
 *
 *  1. **The default is on.** The managed path writes only to `~/.haru/lsp/`, so
 *     a user who opens a Python project gets a working completion without first
 *     finding a settings tab. A migration that stored `undefined` and read it as
 *     "off" would silently re-break exactly the thing this exists to fix — so
 *     the merge has to let the default win over a missing value.
 *  2. **It is per project, and the key is normalized.** `C:/p`, `c:\P\` and
 *     `C:/p/` are the same project, and a toggle that applied to a different
 *     project than the one it was set in is worse than one that did not persist
 *     at all.
 */
import { describe, it, expect, beforeEach } from 'vitest';
import {
  DEFAULT_LSP_AUTO_INSTALL,
  LSP_SETTINGS_STORAGE_KEY,
  lspAutoInstallFor,
  normalizeProjectKey,
  useLspSettings,
} from '../index';

function reset(over: Partial<{ lspAutoInstall: boolean; lspAutoInstallByProject: Record<string, boolean> }> = {}) {
  useLspSettings.setState({
    lspAutoInstall: over.lspAutoInstall ?? DEFAULT_LSP_AUTO_INSTALL,
    lspAutoInstallByProject: over.lspAutoInstallByProject ?? {},
  });
}

beforeEach(() => {
  try {
    localStorage.removeItem(LSP_SETTINGS_STORAGE_KEY);
  } catch {
    /* storage unavailable in this environment */
  }
  reset();
});

describe('the default', () => {
  it('is ON, because the managed path touches nothing outside ~/.haru/lsp', () => {
    expect(DEFAULT_LSP_AUTO_INSTALL).toBe(true);
    reset();
    expect(useLspSettings.getState().lspAutoInstall).toBe(true);
  });

  it('reads as on for a project that has never made a choice', () => {
    expect(lspAutoInstallFor({ lspAutoInstall: true, lspAutoInstallByProject: {} }, 'C:/p')).toBe(true);
  });

  it('reads as on for a persisted record with no decision in it', () => {
    // What an upgrade from before the setting existed looks like.
    expect(lspAutoInstallFor({ lspAutoInstall: undefined as never, lspAutoInstallByProject: {} }, 'C:/p')).toBe(true);
  });
});

describe('setLspAutoInstall', () => {
  it('records the choice for the project it was set in', () => {
    reset();
    useLspSettings.getState().setLspAutoInstall(false, 'C:/proj');
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/proj')).toBe(false);
  });

  it('leaves other projects alone', () => {
    reset();
    useLspSettings.getState().setLspAutoInstall(false, 'C:/proj');
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/other')).toBe(true);
  });

  it('does not move the fallback, so a new project still opens with the default', () => {
    // The whole point of keying by project: turning the setting off in one
    // project must not quietly turn it off in every other one.
    reset();
    useLspSettings.getState().setLspAutoInstall(false, 'C:/proj');
    expect(useLspSettings.getState().lspAutoInstall).toBe(true);
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/brand-new')).toBe(true);
  });

  it('changes only the fallback when set with no project', () => {
    reset({ lspAutoInstallByProject: { 'c:/proj': false } });
    useLspSettings.getState().setLspAutoInstall(true);
    expect(useLspSettings.getState().lspAutoInstall).toBe(true);
    // The explicit per-project record still wins over the fallback.
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/proj')).toBe(false);
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/elsewhere')).toBe(true);
  });
});

describe('normalizeProjectKey', () => {
  it('treats the three spellings of one Windows path as one project', () => {
    const key = normalizeProjectKey('C:\\Users\\me\\P\\');
    expect(key).toBe('c:/users/me/p');
    expect(lspAutoInstallFor({ lspAutoInstall: true, lspAutoInstallByProject: { [key]: false } }, 'C:/Users/me/P')).toBe(false);
  });

  it('is empty for no project, which is a real case outside the workspace', () => {
    expect(normalizeProjectKey(null)).toBe('');
    expect(normalizeProjectKey(undefined)).toBe('');
    expect(normalizeProjectKey('   ')).toBe('');
    expect(normalizeProjectKey('C:/p/')).toBe('c:/p');
  });
});

describe('persistence', () => {
  it('writes the decision to its own storage key', () => {
    reset();
    useLspSettings.getState().setLspAutoInstall(false, 'C:/proj');
    const raw = localStorage.getItem(LSP_SETTINGS_STORAGE_KEY);
    expect(raw).toBeTruthy();
    const parsed = JSON.parse(raw!).state;
    expect(parsed.lspAutoInstallByProject['c:/proj']).toBe(false);
    // The per-project record is the whole of a per-project setting; the
    // fallback is untouched and stays at the default.
    expect(parsed.lspAutoInstall).toBe(true);
  });

  it('survives a reload through the persisted record', () => {
    reset();
    useLspSettings.getState().setLspAutoInstall(false, 'C:/proj');
    useLspSettings.getState().setLspAutoInstall(true, 'C:/other');
    // What rehydrating from the written blob looks like.
    const saved = JSON.parse(localStorage.getItem(LSP_SETTINGS_STORAGE_KEY)!).state;
    reset(saved);
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/proj')).toBe(false);
    expect(lspAutoInstallFor(useLspSettings.getState(), 'C:/other')).toBe(true);
  });

  it('does not write into the main app blob', () => {
    // The hot-exit blob is versioned with a migrate() chain three other parts of
    // the app depend on; a language-server preference has no business in it.
    expect(LSP_SETTINGS_STORAGE_KEY).not.toBe('haru-storage');
  });
});
