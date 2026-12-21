/**
 * The harness-write bridge, on the two points that are invisible from the UI:
 *
 *  - the bus subscription is a singleton with a reset hook, and the reset used
 *    to leave the old listener attached, so after a reset one agent write ran
 *    the handler twice (two disk reads, two model updates, two didChange);
 *  - resolving a conflict in favour of the agent changes the buffer while the
 *    tab may not even be mounted, so the LSP has to be told here - the editor's
 *    own change handler only exists while its instance is alive.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invokeMock(...args) }));

const didChange = vi.fn();
vi.mock('../../lsp/lspClient', () => ({
  getLspClient: () => ({ didChange }),
}));

vi.mock('../monacoSetup', () => ({
  extForName: (path: string) => (/\.([A-Za-z0-9]+)$/.exec(path)?.[1] ?? '').toLowerCase(),
  pathToUri: (path: string) => `file:///${path.replace(/\\/g, '/')}`,
}));

const storeState = {
  dirtyFiles: [] as string[],
  setFileDirty: vi.fn(),
  setSlidePanelTabContent: vi.fn(),
};
vi.mock('../../../store', () => ({
  useStore: { getState: () => storeState },
}));

const model = {
  isDisposed: () => false,
  getValue: () => 'mine',
  getFullModelRange: () => ({ startLineNumber: 1, startColumn: 1, endLineNumber: 99, endColumn: 1 }),
  pushEditOperations: vi.fn(),
  getVersionId: () => 7,
};
vi.mock('monaco-editor', () => ({
  editor: { getModel: () => model },
  Uri: { parse: (value: string) => value },
}));

import { globalEventBus } from '../../agent/stream/event-bus';
import {
  _resetEditorHarnessSyncForTesting,
  initEditorHarnessSync,
  resolveConflict,
} from '../editorHarnessSync';

const PATH = 'C:/proj/src/a.ts';
const AGENT_TEXT = '// from the agent\nexport const a = 1;';

async function flush(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

describe('editorHarnessSync', () => {
  beforeEach(() => {
    _resetEditorHarnessSyncForTesting();
    globalEventBus.clear();
    invokeMock.mockReset();
    invokeMock.mockResolvedValue(AGENT_TEXT);
    didChange.mockClear();
    model.pushEditOperations.mockClear();
    storeState.dirtyFiles = [];
    storeState.setFileDirty.mockClear();
    storeState.setSlidePanelTabContent.mockClear();
  });

  it('handles one agent write once after a reset + re-init', async () => {
    initEditorHarnessSync();
    _resetEditorHarnessSyncForTesting();
    initEditorHarnessSync();

    globalEventBus.emit('agent-stream:file_changed', { path: PATH, action: 'agent_write' });
    await flush();

    // Two listeners would read the file twice.
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it('syncs the language server when a conflict is resolved in the agent’s favour', async () => {
    initEditorHarnessSync();
    storeState.dirtyFiles = [PATH];

    // A harness write to a dirty buffer is parked as a conflict.
    globalEventBus.emit('agent-stream:file_changed', { path: PATH, action: 'agent_write' });
    await flush();
    expect(didChange).not.toHaveBeenCalled();

    resolveConflict(PATH, 'accept-agent');

    expect(model.pushEditOperations).toHaveBeenCalledTimes(1);
    expect(storeState.setFileDirty).toHaveBeenCalledWith(PATH, false);
    // The server still holds the pre-conflict text; the tab may be unmounted,
    // so the editor cannot be the sender.
    expect(didChange).toHaveBeenCalledWith(
      'ts',
      expect.stringContaining(PATH),
      AGENT_TEXT,
      7,
    );
  });

  it('keeps my buffer and tells nobody when the conflict is resolved the other way', async () => {
    initEditorHarnessSync();
    storeState.dirtyFiles = [PATH];
    globalEventBus.emit('agent-stream:file_changed', { path: PATH, action: 'agent_write' });
    await flush();

    resolveConflict(PATH, 'keep-mine');

    expect(model.pushEditOperations).not.toHaveBeenCalled();
    expect(didChange).not.toHaveBeenCalled();
  });
});
