/**
 * Split conversation state: the two-pane layout is runtime state in the agent
 * store and a persisted mirror in the agent-window prefs. These tests pin the
 * transitions, the 30/70 clamp, the restore/fallback rule and the rail entry
 * point.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import {
  clampSplitRatio,
  restoreSplitView,
  useAgentWindowStore,
  type SplitViewState,
} from '../agentStore';
import { useAgentPrefs } from '../prefs';

const SINGLE: SplitViewState = {
  active: false,
  ratio: 0.5,
  secondaryConversationId: null,
  focusedPane: 'primary',
};

beforeEach(() => {
  useAgentWindowStore.setState({
    view: 'home',
    openConversationId: null,
    split: SINGLE,
    navStack: [{ view: 'home', conversationId: null }],
    navIndex: 0,
    closedThreadIds: [],
    pending: [],
  });
  useAgentPrefs.setState({
    lastThreadId: null,
    splitActive: false,
    splitRatio: 0.5,
    splitSecondaryConversationId: null,
  });
});

describe('split ratio', () => {
  it('clamps to 30-70 and rejects non-numbers', () => {
    expect(clampSplitRatio(0.1)).toBe(0.3);
    expect(clampSplitRatio(0.9)).toBe(0.7);
    expect(clampSplitRatio(0.62)).toBe(0.62);
    expect(clampSplitRatio(Number.NaN)).toBe(0.5);
  });

  it('persists the clamped ratio in the agent prefs', () => {
    useAgentWindowStore.getState().setSplitRatio(0.95);
    expect(useAgentWindowStore.getState().split.ratio).toBe(0.7);
    expect(useAgentPrefs.getState().splitRatio).toBe(0.7);
  });
});

describe('restore', () => {
  it('restores an active split with its right pane', () => {
    const restored = restoreSplitView({
      active: true,
      ratio: 0.62,
      secondaryConversationId: 't2',
    });
    expect(restored).toEqual({
      active: true,
      ratio: 0.62,
      secondaryConversationId: 't2',
      focusedPane: 'primary',
    });
  });

  it('falls back to the single view when the stored session is gone', () => {
    const restored = restoreSplitView(
      { active: true, ratio: 0.6, secondaryConversationId: 't2' },
      ['t1'],
    );
    expect(restored.active).toBe(false);
    expect(restored.secondaryConversationId).toBeNull();
    // The ratio survives the fallback so reopening a split keeps the layout.
    expect(restored.ratio).toBe(0.6);
  });

  it('keeps an active split with an empty right pane (picker)', () => {
    const restored = restoreSplitView({ active: true, ratio: 0.4, secondaryConversationId: null });
    expect(restored.active).toBe(true);
    expect(restored.secondaryConversationId).toBeNull();
  });

  it('never restores a hidden split', () => {
    expect(restoreSplitView({ active: false, secondaryConversationId: 't2' }).active).toBe(false);
  });
});

describe('split transitions', () => {
  it('opens a chosen thread on the right and focuses it', () => {
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't1' });
    useAgentWindowStore.getState().openSplit('t2');

    const split = useAgentWindowStore.getState().split;
    expect(split.active).toBe(true);
    expect(split.secondaryConversationId).toBe('t2');
    expect(split.focusedPane).toBe('secondary');
    expect(useAgentPrefs.getState().splitActive).toBe(true);
    expect(useAgentPrefs.getState().splitSecondaryConversationId).toBe('t2');
  });

  it('cannot put the left thread on the right; the picker opens instead', () => {
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't1' });
    useAgentWindowStore.getState().openSplit('t1');

    const split = useAgentWindowStore.getState().split;
    expect(split.active).toBe(true);
    expect(split.secondaryConversationId).toBeNull();
    expect(split.focusedPane).toBe('secondary');
  });

  it('closing the split keeps the ratio and clears the right pane', () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.64, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    useAgentWindowStore.getState().closeSplit();

    const split = useAgentWindowStore.getState().split;
    expect(split).toEqual({
      active: false,
      ratio: 0.64,
      secondaryConversationId: null,
      focusedPane: 'primary',
    });
    expect(useAgentPrefs.getState().splitActive).toBe(false);
  });

  it('toggles open and closed', () => {
    useAgentWindowStore.getState().toggleSplit();
    expect(useAgentWindowStore.getState().split.active).toBe(true);
    useAgentWindowStore.getState().toggleSplit();
    expect(useAgentWindowStore.getState().split.active).toBe(false);
  });

  it('picking a session from the picker activates the split', () => {
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't1' });
    useAgentWindowStore.getState().openSplit(null);
    useAgentWindowStore.getState().setSplitConversation('t2');

    const split = useAgentWindowStore.getState().split;
    expect(split.active).toBe(true);
    expect(split.secondaryConversationId).toBe('t2');
    expect(split.focusedPane).toBe('secondary');
  });
});

describe('rail entry point', () => {
  it('opens the chosen thread on the right when a conversation is open', () => {
    useAgentWindowStore.setState({ view: 'conversation', openConversationId: 't1' });
    useAgentWindowStore.getState().openThreadInSplit('t2', '/p');

    expect(useAgentWindowStore.getState().openConversationId).toBe('t1');
    expect(useAgentWindowStore.getState().split.secondaryConversationId).toBe('t2');
  });

  it('opens the chosen thread on the left when no conversation is showing', () => {
    useAgentWindowStore.getState().openThreadInSplit('t2', '/p');

    expect(useAgentWindowStore.getState().view).toBe('conversation');
    expect(useAgentWindowStore.getState().openConversationId).toBe('t2');
    expect(useAgentWindowStore.getState().split.active).toBe(true);
    expect(useAgentWindowStore.getState().split.secondaryConversationId).toBeNull();
  });

  it('a normal rail click replaces the left pane and focuses it', () => {
    useAgentWindowStore.setState({
      view: 'conversation',
      openConversationId: 't1',
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    useAgentWindowStore.getState().openConversation('t3', '/p');

    const state = useAgentWindowStore.getState();
    expect(state.openConversationId).toBe('t3');
    expect(state.split.secondaryConversationId).toBe('t2');
    expect(state.split.focusedPane).toBe('primary');
  });

  it('opening the thread already on the right swaps it with the left', () => {
    useAgentWindowStore.setState({
      view: 'conversation',
      openConversationId: 't1',
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    useAgentWindowStore.getState().openConversation('t2', '/p');

    const state = useAgentWindowStore.getState();
    expect(state.openConversationId).toBe('t2');
    expect(state.split.secondaryConversationId).toBe('t1');
  });

  it('closing a thread that sits on the right closes the split', () => {
    useAgentWindowStore.setState({
      view: 'conversation',
      openConversationId: 't1',
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    useAgentWindowStore.getState().closeThread('t2');

    expect(useAgentWindowStore.getState().split.active).toBe(false);
    expect(useAgentWindowStore.getState().split.secondaryConversationId).toBeNull();
  });
});
