/**
 * One language, one process.
 *
 * The editor's provider registration, the project prewarm and the status
 * surface's retry can all ask for the same language server in the same tick.
 * Each of those used to run its own `lsp_start`: the backend spawned two
 * processes and only the last id was kept, so the first one could never be
 * stopped. These pin the two rules that fix it - concurrent starts join, and a
 * start that resolves after a deliberate stop is stopped, not adopted.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

import { LspClient } from '../lspClient';
import { LanguageRegistry, setLanguageRegistry } from '../languages';

let registry: LanguageRegistry;

function registerTypescript(): void {
  registry.register({
    name: 'TypeScript',
    language_id: 'typescript',
    command: 'typescript-language-server',
    args: ['--stdio'],
    file_extensions: ['ts', 'tsx'],
    enabled: true,
  });
}

function startCalls(): unknown[] {
  return invokeMock.mock.calls.filter(([command]) => command === 'lsp_start');
}

describe('LSP start dedupe', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    registry = new LanguageRegistry();
    setLanguageRegistry(registry);
    registerTypescript();
  });

  it('joins concurrent starts for one language into a single process', async () => {
    const pending: Array<(id: string) => void> = [];
    invokeMock.mockImplementation((command: string) => {
      if (command === 'lsp_start') {
        return new Promise<string>((resolve) => pending.push(resolve));
      }
      if (command === 'lsp_list') return Promise.resolve([]);
      return Promise.resolve(null);
    });

    const client = new LspClient();
    const first = client.startServer('ts', 'C:/proj');
    // A second extension of the same language - the alias case, which used to
    // spawn a second tsserver because the per-extension map had no entry yet.
    const second = client.startServer('tsx', 'C:/proj');
    await Promise.resolve();
    await Promise.resolve();

    expect(startCalls()).toHaveLength(1);

    pending.forEach((resolve) => resolve('srv-1'));
    await expect(first).resolves.toBe('srv-1');
    await expect(second).resolves.toBe('srv-1');
    expect(client.isRunning('ts')).toBe(true);
    expect(client.isRunning('tsx')).toBe(true);
  });

  it('does not adopt a server that was stopped while it was starting', async () => {
    let resolveStart: (id: string) => void = () => {};
    invokeMock.mockImplementation((command: string) => {
      if (command === 'lsp_start') {
        return new Promise<string>((resolve) => {
          resolveStart = resolve;
        });
      }
      if (command === 'lsp_list') return Promise.resolve([]);
      return Promise.resolve(null);
    });

    const client = new LspClient();
    const started = client.startServer('ts', 'C:/proj');
    await Promise.resolve();
    await Promise.resolve();

    const stopped = client.stopServer('ts');
    resolveStart('srv-late');

    await expect(started).rejects.toThrow(/stopped during startup/);
    await stopped;
    // The process exists in the backend, so it is stopped there too rather
    // than being left to run untracked.
    expect(invokeMock).toHaveBeenCalledWith('lsp_stop', { serverId: 'srv-late' });
    expect(client.isRunning('ts')).toBe(false);
  });

  it('init is idempotent: a second call does not double every backend listener', async () => {
    invokeMock.mockImplementation(() => Promise.resolve(null));
    const { listen } = await import('@tauri-apps/api/event');
    const listenMock = listen as unknown as ReturnType<typeof vi.fn>;

    const client = new LspClient();
    await client.init();
    const afterFirst = listenMock.mock.calls.length;
    expect(afterFirst).toBeGreaterThan(0);

    await client.init();
    expect(listenMock.mock.calls.length).toBe(afterFirst);
  });
});
