/**
 * Workspace panel persistence.
 *
 * The panel is thread-independent: switching chats remounts the conversation
 * view (Canvas keys it on `[dir, threadId]`), closing the panel unmounts it,
 * and a restart drops every module. The chrome therefore lives in the agent
 * store at runtime and in the agent prefs on disk, and these tests pin the
 * rules that make the strip survive all three.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { restoreWorkspacePanel, useAgentWindowStore } from '../agentStore';
import {
  MAX_RECENT_CLOSED_TABS,
  MAX_WORKSPACE_TABS,
  normalizeWorkspaceActive,
  normalizeWorkspaceTabs,
  useAgentPrefs,
} from '../prefs';

beforeEach(() => {
  useAgentPrefs.setState({
    workspacePanelOpen: false,
    workspacePanelTabs: [],
    workspacePanelActive: 'review',
    workspacePanelRecentClosed: [],
  });
  useAgentWindowStore.setState({
    workspacePanelOpen: false,
    workspacePanelTabs: [],
    workspacePanelActive: 'review',
    workspacePanelRecentClosed: [],
  });
});

describe('normalizeWorkspaceTabs', () => {
  it('drops unknown surfaces and duplicates', () => {
    expect(normalizeWorkspaceTabs(['review', 'bogus', 'browser', 'review', 7])).toEqual([
      'review',
      'browser',
    ]);
  });

  it('bounds the strip and ignores a non-array blob', () => {
    expect(normalizeWorkspaceTabs(['review', 'browser', 'terminal', 'files', 'graph', 'git', 'sftp']))
      .toHaveLength(MAX_WORKSPACE_TABS);
    expect(normalizeWorkspaceTabs(null)).toEqual([]);
    expect(normalizeWorkspaceTabs('review')).toEqual([]);
  });
});

describe('normalizeWorkspaceActive', () => {
  it('keeps a stored tab only while it is open', () => {
    expect(normalizeWorkspaceActive('graph', ['review', 'graph'])).toBe('graph');
    expect(normalizeWorkspaceActive('graph', ['review'])).toBe('review');
    expect(normalizeWorkspaceActive('bogus', ['review', 'git'])).toBe('git');
  });
});

describe('workspace panel store', () => {
  it('mirrors the strip into prefs so a remount can restore it', () => {
    const store = useAgentWindowStore.getState();
    store.openWorkspaceTab('browser');
    store.openWorkspaceTab('files');

    const prefs = useAgentPrefs.getState();
    expect(prefs.workspacePanelOpen).toBe(true);
    expect(prefs.workspacePanelTabs).toEqual(['browser', 'files']);
    expect(prefs.workspacePanelActive).toBe('files');
  });

  it('keeps the strip when the panel closes and restores the active tab on reopen', () => {
    const store = useAgentWindowStore.getState();
    store.openWorkspaceTab('browser');
    store.openWorkspaceTab('graph');
    store.closeWorkspacePanel();

    expect(useAgentWindowStore.getState().workspacePanelOpen).toBe(false);
    expect(useAgentWindowStore.getState().workspacePanelTabs).toEqual(['browser', 'graph']);
    expect(useAgentPrefs.getState().workspacePanelTabs).toEqual(['browser', 'graph']);

    // No argument means "reopen what was open", not "start on Review".
    useAgentWindowStore.getState().openWorkspacePanel();
    expect(useAgentWindowStore.getState().workspacePanelOpen).toBe(true);
    expect(useAgentWindowStore.getState().workspacePanelActive).toBe('graph');
  });

  it('clears the strip when the last tab closes, so the next open starts on Review', () => {
    const store = useAgentWindowStore.getState();
    store.openWorkspaceTab('browser');
    store.closeWorkspaceTab('browser');

    expect(useAgentWindowStore.getState().workspacePanelOpen).toBe(false);
    expect(useAgentWindowStore.getState().workspacePanelTabs).toEqual([]);
    expect(useAgentWindowStore.getState().workspacePanelRecentClosed).toEqual(['browser']);

    useAgentWindowStore.getState().openWorkspacePanel();
    expect(useAgentWindowStore.getState().workspacePanelActive).toBe('review');
  });

  it('bounds recently closed tabs', () => {
    const store = useAgentWindowStore.getState();
    for (const kind of ['browser', 'files', 'graph', 'git', 'sftp', 'canvas'] as const) {
      store.openWorkspaceTab(kind);
      store.closeWorkspaceTab(kind);
    }
    expect(useAgentPrefs.getState().workspacePanelRecentClosed).toHaveLength(
      MAX_RECENT_CLOSED_TABS,
    );
  });

  it('applies the strip cap where the strip is built, so store and prefs agree', () => {
    const store = useAgentWindowStore.getState();
    // The launcher hides "+" at six, but the Ctrl+Alt chords do not.
    for (const kind of ['review', 'browser', 'terminal', 'files', 'graph', 'git'] as const) {
      store.openWorkspaceTab(kind);
    }
    store.openWorkspaceTab('canvas');

    const runtime = useAgentWindowStore.getState();
    expect(runtime.workspacePanelTabs).toHaveLength(MAX_WORKSPACE_TABS);
    expect(runtime.workspacePanelTabs).toEqual(useAgentPrefs.getState().workspacePanelTabs);
    // The newest tab wins and the oldest one is the one dropped.
    expect(runtime.workspacePanelTabs).not.toContain('review');
    expect(runtime.workspacePanelTabs).toContain('canvas');
    expect(runtime.workspacePanelActive).toBe('canvas');
  });
});

describe('restoreWorkspacePanel', () => {
  it('reads the persisted strip at store creation', () => {
    useAgentPrefs.setState({
      workspacePanelOpen: true,
      workspacePanelTabs: ['browser', 'review'],
      workspacePanelActive: 'browser',
      workspacePanelRecentClosed: ['terminal'],
    });

    expect(restoreWorkspacePanel()).toEqual({
      workspacePanelOpen: true,
      workspacePanelTabs: ['browser', 'review'],
      workspacePanelActive: 'browser',
      workspacePanelRecentClosed: ['terminal'],
    });
  });

  it('never restores an open panel without tabs', () => {
    useAgentPrefs.setState({ workspacePanelOpen: true, workspacePanelTabs: [] });

    const restored = restoreWorkspacePanel();
    expect(restored.workspacePanelOpen).toBe(false);
    expect(restored.workspacePanelActive).toBe('review');
  });

  it('repairs an active tab that is not in the strip', () => {
    useAgentPrefs.setState({
      workspacePanelOpen: true,
      workspacePanelTabs: ['files'],
      workspacePanelActive: 'graph',
    });

    expect(restoreWorkspacePanel().workspacePanelActive).toBe('files');
  });
});
