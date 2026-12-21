import * as monaco from 'monaco-editor';
import { invoke } from '@tauri-apps/api/core';
import { globalEventBus } from '../agent/stream/event-bus';
import { getLspClient } from '../lsp/lspClient';
import { extForName, pathToUri } from './monacoSetup';
import { useStore } from '../../store';

let initialized = false;
/** The bus subscription, kept so a reset (tests, HMR) does not leave a second
 *  listener behind: `initialized = false` alone made the next init subscribe
 *  again while the old handler was still attached, so one event ran twice. */
let unsubscribeFileChanged: (() => void) | null = null;
const pendingConflicts = new Map<string, string | null>();

/** Reset initialization flag - for testing only. */
export function _resetEditorHarnessSyncForTesting(): void {
  initialized = false;
  pendingConflicts.clear();
  unsubscribeFileChanged?.();
  unsubscribeFileChanged = null;
}

async function handleFileChanged(payload: unknown): Promise<void> {
  const p = payload as { path?: string; action?: string };
  if (!p?.path) return;
  const { path, action } = p;

  // user_save is our own echo - ignore to prevent reload loop (Preservation 3.11)
  if (action === 'user_save') return;

  const uri = pathToUri(path);
  const model = monaco.editor.getModel(monaco.Uri.parse(uri));
  if (!model) return; // file not open in any tab

  const isDirty = useStore.getState().dirtyFiles.includes(path);

  let content: string;
  try {
    content = await invoke<string>('read_file', { path });
  } catch {
    return; // read failed silently
  }

  if (isDirty) {
    pendingConflicts.set(path, content);
    globalEventBus.emit('haru:editor-conflict', { path });
    return;
  }

  if (model.isDisposed() || model.getValue() === content) return;

  model.pushEditOperations(
    [],
    [{ range: model.getFullModelRange(), text: content }],
    () => null,
  );

  // Sync Zustand tab content so the prop stays in sync
  useStore.getState().setSlidePanelTabContent(path, content);

  // Notify LSP of the updated document
  const ext = extForName(path.split(/[/\\]/).pop() ?? '');
  if (ext) {
    void getLspClient().didChange(ext, uri, content, model.getVersionId());
  }
}

export function notifyUserSave(path: string, content: string): void {
  globalEventBus.emit('agent-stream:file_changed', { path, action: 'user_save', content });
}

export function resolveConflict(path: string, choice: 'keep-mine' | 'accept-agent'): void {
  if (choice === 'accept-agent') {
    const content = pendingConflicts.get(path);
    if (content != null) {
      const uri = pathToUri(path);
      const model = monaco.editor.getModel(monaco.Uri.parse(uri));
      if (model && !model.isDisposed()) {
        model.pushEditOperations(
          [],
          [{ range: model.getFullModelRange(), text: content }],
          () => null,
        );
        useStore.getState().setFileDirty(path, false);
        useStore.getState().setSlidePanelTabContent(path, content);
        // The buffer is now the agent's text, and the server is still holding
        // the pre-conflict version. The editor's own change handler is not a
        // reliable sender here: the tab may be closed or in the background, in
        // which case no MonacoEditor instance is listening at all.
        const ext = extForName(path.split(/[/\\]/).pop() ?? '');
        if (ext) {
          void getLspClient().didChange(ext, uri, content, model.getVersionId());
        }
      }
    }
  }
  pendingConflicts.delete(path);
}

export function initEditorHarnessSync(): void {
  if (initialized) return;
  initialized = true;
  unsubscribeFileChanged = globalEventBus.on('agent-stream:file_changed', (payload) => {
    void handleFileChanged(payload);
  });
}
