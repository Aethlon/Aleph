import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../../packages/aleph-artifacts/ArtifactWorkspace', () => ({
  default: ({ projectDir }: { projectDir?: string | null }) => (
    <div data-testid="artifact-workspace-mock" data-dir={projectDir ?? 'null'} />
  ),
}));

import Canvas from '../Canvas';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import { useHaruStore } from '../../../store/haruStore';
import type { ConversationItem } from '../../conversations/useConversations';

function conversation(threadId: string, dir: string): ConversationItem {
  return {
    sessionId: `s-${threadId}`,
    threadId,
    sessionIds: [`s-${threadId}`],
    dir,
    title: 'Thread',
    status: 'completed',
    startedAtMs: 1,
    running: false,
  };
}

function renderCanvas(conversations: ConversationItem[] = []) {
  return render(
    <Canvas
      conversations={conversations}
      streaming={false}
      onStop={() => {}}
      focusTick={0}
      loading={false}
    />,
  );
}

beforeEach(() => {
  useAgentWindowStore.setState({
    view: 'prototype',
    openConversationId: null,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'prototype', conversationId: null }],
    navIndex: 0,
  });
  useAgentPrefs.setState({ lastProjectPath: null });
  useHaruStore.setState({ currentProject: null });
});

afterEach(() => {
  cleanup();
});

describe('Canvas prototype route', () => {
  it('renders the Artifact workspace with a null project when none is open', async () => {
    renderCanvas();
    const workspace = await screen.findByTestId('artifact-workspace-mock');
    expect(workspace).toHaveAttribute('data-dir', 'null');
  });

  it('passes the active conversation dir, then the project, then the last project', async () => {
    useAgentPrefs.setState({ lastProjectPath: '/last/proj' });
    const first = renderCanvas();
    expect(await screen.findByTestId('artifact-workspace-mock')).toHaveAttribute('data-dir', '/last/proj');
    first.unmount();

    useHaruStore.setState({ currentProject: { id: 'p1', name: 'Proj', path: '/window/proj' } as never });
    const second = renderCanvas();
    expect(await screen.findByTestId('artifact-workspace-mock')).toHaveAttribute('data-dir', '/window/proj');
    second.unmount();

    useAgentWindowStore.setState({ openConversationId: 't1' });
    const third = renderCanvas([conversation('t1', '/thread/dir')]);
    expect(await screen.findByTestId('artifact-workspace-mock')).toHaveAttribute('data-dir', '/thread/dir');
    third.unmount();
  });
});
