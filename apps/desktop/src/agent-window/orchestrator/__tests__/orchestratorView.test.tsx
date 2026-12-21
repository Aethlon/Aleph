import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useAgentWindowStore } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import { useHaruStore } from '../../../store/haruStore';

const apiMocks = vi.hoisted(() => ({
  harnessStartTask: vi.fn(),
  emitToAgentWindow: vi.fn(),
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessStartTask: apiMocks.harnessStartTask,
}));

vi.mock('../../../lib/windowAgent', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/windowAgent')>();
  return {
    ...actual,
    emitToAgentWindow: apiMocks.emitToAgentWindow,
  };
});

import MelView from '../OrchestratorView';

const project = {
  id: 'p-haru',
  name: 'HARU',
  path: 'C:\\work\\HARU',
  added_at: 1,
  last_opened_at: 2,
  trusted: true,
};

describe('MelView', () => {
  beforeEach(() => {
    useHaruStore.setState({ projects: [project] });
    useAgentWindowStore.setState({
      pending: [],
      openConversationId: null,
    });
    useAgentPrefs.setState({ melStrategy: 'auto', melMaxWorkers: 2 });
    apiMocks.harnessStartTask.mockResolvedValue('session-1');
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it('tags a project from the hash menu', async () => {
    render(<MelView />);
    const composer = screen.getByRole('textbox', { name: 'Message Mel' });
    fireEvent.change(composer, { target: { value: 'Fix auth in #HA' } });

    const option = await screen.findByRole('option', { name: /HARU/ });
    fireEvent.mouseDown(option);

    expect(screen.getByText('HARU', { selector: '.mel-tag' })).toBeInTheDocument();
    expect((composer as HTMLTextAreaElement).value).toContain('#HARU');
  });

  it('starts one Mel run with the tagged projects and auto strategy', async () => {
    render(<MelView />);
    const composer = screen.getByRole('textbox', { name: 'Message Mel' });
    fireEvent.change(composer, { target: { value: 'Fix auth in #HARU' } });
    fireEvent.click(screen.getByRole('button', { name: 'Send to Mel' }));

    await waitFor(() => expect(apiMocks.harnessStartTask).toHaveBeenCalledTimes(1));
    const options = apiMocks.harnessStartTask.mock.calls[0][0] as {
      dir: string;
      prompt: string;
      thread_id: string;
      fresh: boolean;
    };
    expect(options.dir).toBe(project.path);
    expect(options.fresh).toBe(true);
    expect(options.thread_id).toBeTruthy();
    expect(options.prompt).toContain('## Mel request');
    expect(options.prompt).toContain('## Tagged projects');
    expect(options.prompt).toContain('#HARU');
    expect(options.prompt).toContain(project.path);
    expect(options.prompt).toContain('Decide whether to work directly or delegate');
  });

  it('uses the selected team strategy and worker cap', async () => {
    useAgentPrefs.setState({ melStrategy: 'team', melMaxWorkers: 3 });
    render(<MelView />);
    const composer = screen.getByRole('textbox', { name: 'Message Mel' });
    fireEvent.change(composer, { target: { value: 'Build the search agent #HARU' } });
    fireEvent.click(screen.getByRole('button', { name: 'Send to Mel' }));

    await waitFor(() => expect(apiMocks.harnessStartTask).toHaveBeenCalledTimes(1));
    const options = apiMocks.harnessStartTask.mock.calls[0][0] as { prompt: string };
    expect(options.prompt).toContain('Plan first');
    expect(options.prompt).toContain('up to 3 specialist worker(s) in parallel');
  });

  it('has no team panel on the assistant page', () => {
    render(<MelView />);
    expect(document.querySelector('.orch-team')).toBeNull();
    expect(screen.queryByText('Team & plan')).toBeNull();
  });
});
