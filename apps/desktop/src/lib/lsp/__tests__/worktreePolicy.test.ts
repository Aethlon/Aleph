import { beforeEach, describe, expect, it, vi } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
}));
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));

import { applyLspAutoInstallPolicy } from '../lspStore';
import { useHaruStore, type Project } from '../../../store/haruStore';
import { DEFAULT_LSP_AUTO_INSTALL, useLspSettings } from '../../../store';

const base: Project = {
  id: 'p1',
  name: 'Base',
  path: 'C:/base',
  added_at: 0,
  last_opened_at: 0,
  trusted: true,
};

const worktree: Project = {
  ...base,
  id: 'worktree:C:/wt',
  name: 'Base (worktree)',
  path: 'C:/wt',
  policyRoot: 'C:/base',
};

beforeEach(() => {
  mockInvoke.mockReset();
  useHaruStore.setState({ currentProject: null });
  useLspSettings.setState({
    lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL,
    lspAutoInstallByProject: {},
  });
});

describe('applyLspAutoInstallPolicy', () => {
  it('reads a worktree policy from the base project and registers the checkout root', () => {
    useHaruStore.setState({ currentProject: worktree });
    useLspSettings.setState({
      lspAutoInstall: true,
      lspAutoInstallByProject: { 'c:/base': false },
    });

    applyLspAutoInstallPolicy();

    // The browser/client policy comes from the base project; only the worktree
    // root is registered, so the base project's own entry is never overwritten.
    expect(mockInvoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: false,
      root: 'C:/wt',
    });
  });

  it('keeps a normal project on the existing global path', () => {
    useHaruStore.setState({ currentProject: base });
    useLspSettings.setState({ lspAutoInstall: false, lspAutoInstallByProject: {} });

    applyLspAutoInstallPolicy();

    expect(mockInvoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: false,
    });
  });

  it('falls back to the process default when no project is open', () => {
    useLspSettings.setState({ lspAutoInstall: true, lspAutoInstallByProject: {} });

    applyLspAutoInstallPolicy();

    expect(mockInvoke).toHaveBeenCalledWith('lsp_set_auto_install_allowed', {
      allowed: true,
    });
  });
});
