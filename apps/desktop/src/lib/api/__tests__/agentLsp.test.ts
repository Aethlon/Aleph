import { beforeEach, describe, expect, it, vi } from 'vitest';
import { agentLspView } from '../agentLsp';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue({ op: 'symbols', symbols: [] });
  localStorage.clear();
});

describe('agentLspView', () => {
  it('invokes agent_lsp_view with the checkout and camelCase keys', async () => {
    await agentLspView({
      sandboxRoot: 'C:/repo/.worktrees/thread-1',
      path: 'src/app.ts',
      op: 'definition',
      line: 12,
      character: 4,
    });

    expect(invokeMock).toHaveBeenCalledTimes(1);
    const [command, args] = invokeMock.mock.calls[0];
    expect(command).toBe('agent_lsp_view');
    expect(args).toMatchObject({
      // The backend joins this against the checkout before its scope guard, so
      // a relative viewer path can never escape into another project.
      sandboxRoot: 'C:/repo/.worktrees/thread-1',
      path: 'src/app.ts',
      op: 'definition',
      line: 12,
      character: 4,
    });
  });

  it('leaves the position absent for file-level ops', async () => {
    invokeMock.mockResolvedValue({
      op: 'diagnostics',
      confirmed: false,
      state: 'starting or installing',
      version: null,
      summary: { error_count: 0, warning_count: 0, info_count: 0, hint_count: 0 },
      diagnostics: [],
    });

    const result = await agentLspView({
      sandboxRoot: 'C:/repo',
      path: 'src/app.ts',
      op: 'diagnostics',
    });

    const [, args] = invokeMock.mock.calls[0];
    expect(args.line).toBeUndefined();
    expect(args.character).toBeUndefined();
    expect(result).toMatchObject({ op: 'diagnostics', confirmed: false });
  });

  it('resolves the install policy from the base project, not the worktree path', async () => {
    localStorage.setItem(
      'haru-lsp-settings',
      JSON.stringify({
        state: {
          lspAutoInstall: true,
          lspAutoInstallByProject: { 'c:/repo': false },
        },
        version: 1,
      }),
    );

    await agentLspView({
      sandboxRoot: 'C:/Users/me/AppData/haru/worktrees/thread-1',
      projectPath: 'C:/repo',
      path: 'src/app.ts',
      op: 'diagnostics',
    });

    const [, args] = invokeMock.mock.calls[0];
    expect(args.allowInstall).toBe(false);
  });

  it('honours an explicit allowInstall override', async () => {
    await agentLspView({
      sandboxRoot: 'C:/repo',
      path: 'src/app.ts',
      op: 'symbols',
      allowInstall: false,
    });
    const [, args] = invokeMock.mock.calls[0];
    expect(args.allowInstall).toBe(false);
  });
});
