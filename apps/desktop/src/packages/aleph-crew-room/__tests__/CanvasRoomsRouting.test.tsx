import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../RoomsWorkspace', () => ({
  default: ({ projectDir, initialRoomId }: { projectDir?: string | null; initialRoomId?: string | null }) => (
    <div
      data-testid="rooms-workspace-mock"
      data-dir={projectDir ?? 'null'}
      data-initial-room={initialRoomId ?? 'null'}
    />
  ),
}));

import Canvas from '../../../agent-window/canvas/Canvas';
import { useAgentWindowStore } from '../../../agent-window/agentStore';
import { useAgentPrefs } from '../../../agent-window/prefs';
import { useHaruStore } from '../../../store/haruStore';
import type { ConversationItem } from '../../../agent-window/conversations/useConversations';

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
    view: 'rooms',
    openConversationId: null,
    openRoomId: null,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'rooms', conversationId: null }],
    navIndex: 0,
  });
  useAgentPrefs.setState({ lastProjectPath: null });
  useHaruStore.setState({ currentProject: null });
});

afterEach(() => {
  cleanup();
});

describe('Canvas rooms route', () => {
  it('renders the Rooms workspace with a null project when none is open', async () => {
    renderCanvas();
    const workspace = await screen.findByTestId('rooms-workspace-mock');
    expect(workspace).toHaveAttribute('data-dir', 'null');
  });

  it('passes the active conversation dir, then the project, then the last project', async () => {
    useAgentPrefs.setState({ lastProjectPath: '/last/proj' });
    const first = renderCanvas();
    expect(await screen.findByTestId('rooms-workspace-mock')).toHaveAttribute('data-dir', '/last/proj');
    first.unmount();

    useHaruStore.setState({ currentProject: { id: 'p1', name: 'Proj', path: '/window/proj' } as never });
    const second = renderCanvas();
    expect(await screen.findByTestId('rooms-workspace-mock')).toHaveAttribute('data-dir', '/window/proj');
    second.unmount();

    useAgentWindowStore.setState({ openConversationId: 't1' });
    const third = renderCanvas([conversation('t1', '/thread/dir')]);
    expect(await screen.findByTestId('rooms-workspace-mock')).toHaveAttribute('data-dir', '/thread/dir');
    third.unmount();
  });

  it('passes the rail-selected room id into the Rooms workspace', async () => {
    useAgentWindowStore.setState({ openRoomId: 'room-42' });
    renderCanvas();
    expect(await screen.findByTestId('rooms-workspace-mock')).toHaveAttribute(
      'data-initial-room',
      'room-42',
    );
  });
});
