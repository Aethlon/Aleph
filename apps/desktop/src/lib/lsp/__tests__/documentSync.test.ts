/**
 * The document lifecycle, which is where diagnostics actually come from.
 *
 * Two defects are pinned here:
 *
 *  1. **The cold-open race.** `registerLspProviders` starts the server and the
 *     editor sends `didOpen` in the same tick. `lsp_start` is async, so the
 *     notification used to be dropped — the first file of a language had no
 *     document on its own server until the user typed.
 *  2. **Two version writers.** `MonacoEditor` counts its own versions while
 *     `editorHarnessSync` sends `model.getVersionId()`. After an agent write the
 *     editor's next counter value could repeat what the harness had just sent,
 *     and LSP requires strict increase.
 *
 * The replay is also what a crash restart depends on: a new process has an empty
 * document table, and without re-announcing the files the editor still has open,
 * the next `didChange` arrives for a document the server never opened.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));

import { LspClient } from '../lspClient';
import { LanguageRegistry, getLanguageRegistry, setLanguageRegistry } from '../languages';

const TS = 'file:///C:/proj/a.ts';
const TSX = 'file:///C:/proj/b.tsx';

interface Notification {
  serverId: string;
  method: string;
  params: {
    textDocument: { uri: string; version: number; text?: string; languageId?: string };
  };
}

function notifications(): Notification[] {
  return invokeMock.mock.calls
    .filter(([command]) => command === 'lsp_send_notification')
    .map(([, args]) => args as Notification);
}

function registerTypescript(): void {
  getLanguageRegistry().register({
    name: 'TypeScript',
    language_id: 'typescript',
    command: 'typescript-language-server',
    args: ['--stdio'],
    file_extensions: ['ts', 'tsx'],
    enabled: true,
  });
}

describe('LSP document lifecycle', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    setLanguageRegistry(new LanguageRegistry());
    registerTypescript();
    invokeMock.mockImplementation((command: string) => {
      if (command === 'lsp_start') return Promise.resolve('srv-1');
      if (command === 'lsp_list') return Promise.resolve([]);
      if (command === 'lsp_watch_dir' || command === 'lsp_unwatch_dir') return Promise.resolve(null);
      return Promise.resolve(null);
    });
  });

  it('announces a document that opened before its server finished starting', async () => {
    const client = new LspClient();
    await client.didOpen('ts', TS, 'const x = 1', 1);
    expect(notifications()).toHaveLength(0);

    await client.startServer('ts', 'C:/proj');

    const opens = notifications().filter((n) => n.method === 'textDocument/didOpen');
    expect(opens).toHaveLength(1);
    expect(opens[0].params.textDocument.uri).toBe(TS);
    expect(opens[0].params.textDocument.text).toBe('const x = 1');
    expect(opens[0].params.textDocument.languageId).toBe('typescript');
  });

  it('replays the current text, not the text from when the file opened', async () => {
    const client = new LspClient();
    await client.didOpen('ts', TS, 'const x = 1', 1);
    await client.didChange('ts', TS, 'const x = 2', 5);

    await client.startServer('ts', 'C:/proj');

    const opens = notifications().filter((n) => n.method === 'textDocument/didOpen');
    expect(opens[opens.length - 1]?.params.textDocument.text).toBe('const x = 2');
  });

  it('never announces a version it has already announced', async () => {
    const client = new LspClient();
    await client.startServer('ts', 'C:/proj');
    await client.didOpen('ts', TS, 'a', 1);

    // The editor's counter and the harness's model version are unrelated. Both
    // may ask for the same number; the server must still see an increase.
    await client.didChange('ts', TS, 'b', 1);
    await client.didChange('ts', TS, 'c', 1);

    const versions = notifications()
      .filter((n) => n.method === 'textDocument/didChange')
      .map((n) => n.params.textDocument.version);
    expect(versions).toHaveLength(2);
    expect(versions[1]).toBeGreaterThan(versions[0]);
  });

  it('routes a second extension of the same language to the running server', async () => {
    const client = new LspClient();
    await client.startServer('ts', 'C:/proj');
    await client.didOpen('tsx', TSX, 'const y = <div />', 1);

    const opens = notifications().filter((n) => n.method === 'textDocument/didOpen');
    expect(opens).toHaveLength(1);
    expect(opens[0].serverId).toBe('srv-1');
    expect(opens[0].params.textDocument.uri).toBe(TSX);
  });

  it('forgets a document that was closed before the server came up', async () => {
    const client = new LspClient();
    await client.didOpen('ts', TS, 'const x = 1', 1);
    await client.didClose('ts', TS);

    await client.startServer('ts', 'C:/proj');

    expect(notifications().filter((n) => n.method === 'textDocument/didOpen')).toHaveLength(0);
  });

  it('re-announces a reopened document as a change, never a second didOpen', async () => {
    const client = new LspClient();
    await client.startServer('ts', 'C:/proj');
    await client.didOpen('ts', TS, 'a', 1);
    // A close/reopen race (or a stale latch) asking for the same URI again is a
    // protocol violation if it goes out as didOpen.
    await client.didOpen('ts', TS, 'b', 1);

    const opens = notifications().filter((n) => n.method === 'textDocument/didOpen');
    const changes = notifications().filter((n) => n.method === 'textDocument/didChange');
    expect(opens).toHaveLength(1);
    expect(changes).toHaveLength(1);
    expect(changes[0].params.textDocument.version).toBeGreaterThan(
      opens[0].params.textDocument.version,
    );
  });

  it('carries the automatic-install opt-out into the start', async () => {
    const client = new LspClient();
    client.setAutoInstallAllowed(false);

    await client.startServer('ts', 'C:/proj');

    expect(invokeMock).toHaveBeenCalledWith('lsp_set_auto_install_allowed', { allowed: false });
    const start = invokeMock.mock.calls.find(([command]) => command === 'lsp_start');
    expect(start?.[1]).toMatchObject({ allowInstall: false });
  });

  it('installs the backend project watcher with the workspace', async () => {
    const client = new LspClient();
    await client.watchWorkspace('C:/proj');
    expect(invokeMock).toHaveBeenCalledWith('lsp_watch_dir', { dir: 'C:/proj' });
  });

  it('stops the previous project watcher when the root moves', async () => {
    const client = new LspClient();
    await client.setWorkspaceRoot('C:/proj');
    await client.watchWorkspace('C:/proj');
    await client.setWorkspaceRoot('C:/other');

    expect(invokeMock).toHaveBeenCalledWith('lsp_unwatch_dir', { dir: 'C:/proj' });
  });
});
