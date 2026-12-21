import { beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));

import { LspClient } from '../lspClient';
import { LanguageRegistry, getLanguageRegistry, setLanguageRegistry } from '../languages';

function row(overrides: Record<string, unknown> = {}) {
  return {
    name: 'PHP',
    language_id: 'php',
    command: 'intelephense',
    args: ['--stdio'],
    file_extensions: ['php'],
    initialization_options: null,
    enabled: true,
    builtin: true,
    running: false,
    server_id: null,
    last_error: null,
    last_error_at: null,
    source: 'builtin',
    extension_id: null,
    ...overrides,
  };
}

describe('LspClient.init registry wiring', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    setLanguageRegistry(new LanguageRegistry());
  });

  it('registers the complete backend list, including the extra built-ins', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'lsp_list_servers') return Promise.resolve([row()]);
      return Promise.resolve(undefined);
    });

    await new LspClient().init();

    const registry = getLanguageRegistry();
    expect(registry.getConfigForExtension('php')?.command).toBe('intelephense');
  });

  it('does not register a disabled server', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'lsp_list_servers') return Promise.resolve([row({ enabled: false })]);
      return Promise.resolve(undefined);
    });

    await new LspClient().init();

    expect(getLanguageRegistry().getConfigForExtension('php')).toBeUndefined();
  });

  it('withdraws a server when its extension is disabled at runtime', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'lsp_list_servers') return Promise.resolve([row()]);
      return Promise.resolve(undefined);
    });
    const client = new LspClient();
    await client.init();
    expect(getLanguageRegistry().getConfigForExtension('php')?.command).toBe('intelephense');

    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'lsp_list_servers') return Promise.resolve([row({ enabled: false })]);
      return Promise.resolve(undefined);
    });
    await client.refreshConfigs();
    expect(getLanguageRegistry().getConfigForExtension('php')).toBeUndefined();
  });

  it('falls back to the shipped defaults when the list command is unavailable', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'lsp_list_servers') return Promise.reject(new Error('no such command'));
      if (cmd === 'lsp_get_default_configs') {
        return Promise.resolve([
          {
            name: 'Rust',
            language_id: 'rust',
            command: 'rust-analyzer',
            args: [],
            file_extensions: ['rs'],
            enabled: true,
          },
        ]);
      }
      if (cmd === 'lsp_extra_configs') {
        return Promise.resolve([
          {
            name: 'PHP',
            language_id: 'php',
            command: 'intelephense',
            args: ['--stdio'],
            file_extensions: ['php'],
            enabled: true,
          },
        ]);
      }
      return Promise.resolve(undefined);
    });

    await new LspClient().init();

    const registry = getLanguageRegistry();
    expect(registry.getConfigForExtension('rs')?.command).toBe('rust-analyzer');
    expect(registry.getConfigForExtension('php')?.command).toBe('intelephense');
  });
});
