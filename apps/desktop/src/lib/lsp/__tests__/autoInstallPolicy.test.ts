import { describe, expect, it, vi } from 'vitest';
import { lspAutoInstallFor } from '../../../store';
import {
  LSP_SETTINGS_STORAGE_KEY,
  lspPolicySignature,
  lspPolicyTarget,
  normalizeProjectKey,
  pickInitialProjectPath,
  pushLspAutoInstallPolicies,
  pushLspAutoInstallPolicy,
  readPersistedLspSettings,
  resolveLspAutoInstall,
  worktreeProjectMetadata,
  type PersistedLspSettings,
} from '../autoInstallPolicy';

/** The store's input shape, for the parity assertions. */
function asStoreState(settings: PersistedLspSettings) {
  return {
    lspAutoInstall: settings.lspAutoInstall ?? true,
    lspAutoInstallByProject: settings.lspAutoInstallByProject ?? {},
  };
}

describe('normalizeProjectKey', () => {
  it('matches the IDE key normalisation', () => {
    expect(normalizeProjectKey('C:\\Users\\me\\Proj\\')).toBe('c:/users/me/proj');
    expect(normalizeProjectKey('C:/Users/me/Proj')).toBe('c:/users/me/proj');
    expect(normalizeProjectKey('  ')).toBe('');
    expect(normalizeProjectKey(null)).toBe('');
  });
});

describe('resolveLspAutoInstall', () => {
  it('defaults ON when nothing is persisted', () => {
    expect(resolveLspAutoInstall(null, 'C:/p')).toBe(true);
    expect(resolveLspAutoInstall({}, 'C:/p')).toBe(true);
    expect(resolveLspAutoInstall({ lspAutoInstall: undefined as never }, 'C:/p')).toBe(true);
  });

  it('honours the fallback and a per-project override', () => {
    expect(resolveLspAutoInstall({ lspAutoInstall: false }, 'C:/p')).toBe(false);
    expect(
      resolveLspAutoInstall(
        { lspAutoInstall: true, lspAutoInstallByProject: { 'c:/proj': false } },
        'C:\\Proj\\',
      ),
    ).toBe(false);
    expect(
      resolveLspAutoInstall(
        { lspAutoInstall: false, lspAutoInstallByProject: { 'c:/proj': true } },
        'C:/Proj',
      ),
    ).toBe(true);
  });

  it('agrees with the IDE store for every case it can represent', () => {
    const settings: PersistedLspSettings[] = [
      {},
      { lspAutoInstall: true },
      { lspAutoInstall: false },
      { lspAutoInstall: true, lspAutoInstallByProject: { 'c:/proj': false } },
      { lspAutoInstall: false, lspAutoInstallByProject: { 'c:/proj': true } },
    ];
    for (const value of settings) {
      for (const path of [null, '', 'C:/proj', 'C:\\Proj\\', 'C:/other']) {
        expect(
          resolveLspAutoInstall(value, path),
          `${JSON.stringify(value)} @ ${path}`,
        ).toBe(lspAutoInstallFor(asStoreState(value), path));
      }
    }
  });
});

describe('readPersistedLspSettings', () => {
  it('reads the zustand persist envelope and tolerates garbage', () => {
    const storage = {
      getItem: (key: string) =>
        key === LSP_SETTINGS_STORAGE_KEY
          ? JSON.stringify({ state: { lspAutoInstall: false }, version: 1 })
          : null,
    };
    expect(readPersistedLspSettings(storage)).toEqual({ lspAutoInstall: false });

    expect(readPersistedLspSettings({ getItem: () => null })).toBeNull();
    expect(readPersistedLspSettings({ getItem: () => '{not json' })).toBeNull();
    expect(readPersistedLspSettings(null)).toBeNull();
  });
});

describe('pickInitialProjectPath', () => {
  const projects = [{ path: 'C:/first' }, { path: 'C:/second' }];

  it('keeps the last selected project when it still exists', () => {
    expect(pickInitialProjectPath(projects, 'C:/second')).toBe('C:/second');
  });

  it('falls back to the first project, then null', () => {
    expect(pickInitialProjectPath(projects, 'C:/gone')).toBe('C:/first');
    expect(pickInitialProjectPath(projects, null)).toBe('C:/first');
    expect(pickInitialProjectPath([], 'C:/gone')).toBeNull();
  });
});

describe('worktree policy metadata', () => {
  it('reads a normal project policy from its own path', () => {
    expect(lspPolicyTarget({ path: 'C:/base' })).toEqual({ policyPath: 'C:/base' });
    expect(lspPolicyTarget(null)).toEqual({ policyPath: '' });
  });

  it('reads a worktree policy from the base and registers the checkout root', () => {
    expect(lspPolicyTarget({ path: 'C:/worktrees/t1', policyRoot: 'C:/base' })).toEqual({
      policyPath: 'C:/base',
      registerRoot: 'C:/worktrees/t1',
    });
  });

  it('keeps the worktree checkout path while recording the base project', () => {
    expect(
      worktreeProjectMetadata({ name: 'Repo', path: 'C:/base' }, 'C:/worktrees/t1'),
    ).toEqual({
      id: 'worktree:C:/worktrees/t1',
      name: 'Repo (worktree)',
      path: 'C:/worktrees/t1',
      trusted: true,
      policyRoot: 'C:/base',
    });
  });
});

describe('pushLspAutoInstallPolicy', () => {
  it('pushes the resolved value for that project, never the global default', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const allowed = await pushLspAutoInstallPolicy('C:/proj', {
      read: () => ({ lspAutoInstall: true, lspAutoInstallByProject: { 'c:/proj': false } }),
      invoke,
    });
    expect(allowed).toBe(false);
    expect(invoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: false,
      root: 'C:/proj',
    });
  });

  it('returns the decided policy even when the command is unavailable', async () => {
    const invoke = vi.fn().mockRejectedValue(new Error('no such command'));
    await expect(
      pushLspAutoInstallPolicy('C:/proj', { read: () => null, invoke }),
    ).resolves.toBe(true);
    expect(invoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: true,
      root: 'C:/proj',
    });
  });
});

describe('pushLspAutoInstallPolicies', () => {
  it('pushes one per-project entry for every known project', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const pushed = await pushLspAutoInstallPolicies(
      [{ path: 'C:/a' }, { path: 'C:/b' }, { path: '   ' }],
      {
        read: () => ({
          lspAutoInstall: true,
          lspAutoInstallByProject: { 'c:/b': false },
        }),
        invoke,
      },
    );
    expect(pushed).toBe(2);
    expect(invoke).toHaveBeenNthCalledWith(1, 'lsp_set_auto_install_allowed', {
      allowed: true,
      root: 'C:/a',
    });
    expect(invoke).toHaveBeenNthCalledWith(2, 'lsp_set_auto_install_allowed', {
      allowed: false,
      root: 'C:/b',
    });
  });

  it('keeps pushing after one project command fails', async () => {
    const invoke = vi
      .fn()
      .mockRejectedValueOnce(new Error('first failed'))
      .mockResolvedValueOnce(undefined);
    const pushed = await pushLspAutoInstallPolicies(
      [{ path: 'C:/a' }, { path: 'C:/b' }],
      { read: () => ({ lspAutoInstall: false }), invoke },
    );
    expect(pushed).toBe(1);
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it('resolves a worktree entry from its base project without touching the base key', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const pushed = await pushLspAutoInstallPolicies(
      [{ path: 'C:/worktrees/t1', policyRoot: 'C:/base' }],
      {
        read: () => ({
          lspAutoInstall: true,
          lspAutoInstallByProject: { 'c:/base': false },
        }),
        invoke,
      },
    );
    expect(pushed).toBe(1);
    expect(invoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: false,
      root: 'C:/worktrees/t1',
    });
  });
});

describe('lspPolicySignature', () => {
  it('changes only when a project or its resolved policy changes', () => {
    const projects = [{ path: 'C:/a' }, { path: 'C:/b' }];
    const base = lspPolicySignature(projects, { lspAutoInstall: true });
    expect(lspPolicySignature(projects, { lspAutoInstall: true })).toBe(base);

    const override = lspPolicySignature(projects, {
      lspAutoInstall: true,
      lspAutoInstallByProject: { 'c:/b': false },
    });
    expect(override).not.toBe(base);

    const added = lspPolicySignature([...projects, { path: 'C:/c' }], {
      lspAutoInstall: true,
    });
    expect(added).not.toBe(base);
  });
});
