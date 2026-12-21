import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import ThreadTranscript from '../ThreadTranscript';
import type { CanonicalThread, CanonicalThreadMessage } from '../../../../lib/agent/thread/useCanonicalThread';
import { RUN_FIXTURES, type RunFixtureKind } from '../../fixtures/runs';

function thread(over: Partial<CanonicalThread> = {}): CanonicalThread {
  return {
    projectDir: 'C:/work/a',
    threadId: 't1',
    thread: null,
    threads: [],
    messages: [],
    lastUserPrompt: '',
    liveText: '',
    liveTool: null,
    queue: [],
    running: false,
    canSteer: false,
    busy: false,
    loading: false,
    error: null,
    unavailable: false,
    draftKey: 't1',
    reconcilePhase: 'idle',
    reconcileChecking: false,
    reconcileError: null,
    checkStatus: vi.fn().mockResolvedValue(undefined),
    selectThread: vi.fn(),
    startNewThread: vi.fn(),
    send: vi.fn().mockResolvedValue({ ok: true, status: 'started' }),
    steer: vi.fn().mockResolvedValue({ ok: true, status: 'steered' }),
    stop: vi.fn().mockResolvedValue(undefined),
    cancelQueued: vi.fn().mockResolvedValue(undefined),
    refresh: vi.fn().mockResolvedValue(undefined),
    ...over,
  };
}

describe('ThreadTranscript', () => {
  function fromRun(kind: RunFixtureKind): CanonicalThread {
    const { section } = RUN_FIXTURES[kind];
    const messages: CanonicalThreadMessage[] = (section.messages ?? []).map((message, index) => ({
      id: `${section.session_id}:${message.seq ?? index}`,
      role: message.role === 'user' || message.role === 'assistant' ? message.role : 'system',
      content: message.content,
      timestamp: message.ts ?? 0,
      sessionId: section.session_id,
      status: 'done',
    }));
    return thread({
      messages,
      error: section.error ?? null,
      thread: {
        threadId: 't1',
        title: 'Run',
        status: section.status ?? 'completed',
        running: false,
        startedAtMs: 1_000,
        queuedCount: 0,
        worktree: null,
        remoteServerId: null,
        pending: false,
      },
    });
  }

  function renderThread(value: CanonicalThread) {
    render(<ThreadTranscript thread={value} onPickThread={() => {}} onNewThread={() => {}} />);
  }

  it('renders a completed run with its answer', () => {
    renderThread(fromRun('completed'));
    expect(screen.getByText('The parser now handles quoted strings.')).toBeInTheDocument();
    expect(screen.getByText('Run completed')).toBeInTheDocument();
  });

  it('renders a stopped run as stopped with the partial answer', () => {
    renderThread(fromRun('stopped'));
    expect(screen.getByText('Run stopped')).toBeInTheDocument();
    expect(screen.queryByText('Run completed')).toBeNull();
    expect(screen.getByText(/Partial answer before the stop/)).toBeInTheDocument();
  });

  it('renders a failed run with the reason and the partial answer', () => {
    renderThread(fromRun('failed'));
    expect(screen.getByText('Run failed')).toBeInTheDocument();
    expect(screen.getAllByText(/image_url is not supported by this model/).length).toBeGreaterThan(0);
    expect(screen.getByText('I could not read the image with this model.')).toBeInTheDocument();
  });

  it('renders an image-attachment run without hiding the answer', () => {
    renderThread(fromRun('image-attachment'));
    expect(screen.getByText('Describe the mockup')).toBeInTheDocument();
    expect(screen.getByText('The mockup shows a two-column settings dialog.')).toBeInTheDocument();
  });

  it('holds the live reply across the terminal transition until it is durable', () => {
    const live = thread({
      running: true,
      liveText: 'Live reply',
      messages: [
        { id: 'u1', role: 'user', content: 'Do it', timestamp: 1, sessionId: 's1', status: 'done' },
        { id: 'a1', role: 'assistant', content: 'Live reply', timestamp: 2, sessionId: 's1', status: 'running', live: true },
      ],
    });
    const { rerender } = render(
      <ThreadTranscript thread={live} onPickThread={() => {}} onNewThread={() => {}} />,
    );

    // The hook cleared its live mirror but the durable row is not there yet.
    rerender(
      <ThreadTranscript
        thread={thread({
          running: false,
          liveText: '',
          messages: [
            { id: 'u1', role: 'user', content: 'Do it', timestamp: 1, sessionId: 's1', status: 'done' },
          ],
        })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );
    expect(screen.getByText('Live reply')).toBeInTheDocument();
    expect(screen.getByText('final reply')).toBeInTheDocument();

    // The durable row lands: the held copy is dropped, exactly one remains.
    rerender(
      <ThreadTranscript
        thread={thread({
          running: false,
          liveText: '',
          messages: [
            { id: 'u1', role: 'user', content: 'Do it', timestamp: 1, sessionId: 's1', status: 'done' },
            { id: 'a1', role: 'assistant', content: 'Live reply', timestamp: 2, sessionId: 's1', status: 'done' },
          ],
        })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );
    expect(screen.queryByText('final reply')).toBeNull();
    expect(screen.getAllByText('Live reply')).toHaveLength(1);
  });

  it('renders compact user and assistant turns', () => {
    render(
      <ThreadTranscript
        thread={thread({
          messages: [
            { id: 'u1', role: 'user', content: 'Fix the parser', timestamp: 1, sessionId: 's1', status: 'done' },
            { id: 'a1', role: 'assistant', content: 'Done — tests pass.', timestamp: 2, sessionId: 's1', status: 'done' },
          ],
        })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    expect(screen.getByText('You')).toBeInTheDocument();
    expect(screen.getByText('Haru')).toBeInTheDocument();
    expect(screen.getByText('Fix the parser')).toBeInTheDocument();
    expect(screen.getByText(/Done — tests pass\./)).toBeInTheDocument();
  });

  it('runs an example from the empty state instead of only prefilling', () => {
    const send = vi.fn().mockResolvedValue({ ok: true, status: 'started' });
    render(
      <ThreadTranscript
        thread={thread({ send })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /Explain project/i }));
    expect(send).toHaveBeenCalledWith('Explain the architecture of this project');
  });

  it('renders queued follow-ups with a cancel action', () => {
    const cancelQueued = vi.fn().mockResolvedValue(undefined);
    render(
      <ThreadTranscript
        thread={thread({
          messages: [
            { id: 'u1', role: 'user', content: 'Start the run', timestamp: 1, sessionId: 's1', status: 'done' },
          ],
          running: true,
          queue: [{ id: 'queued-1', prompt: 'Then run the tests', ts: 3 }],
          cancelQueued,
        })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /Cancel queued follow-up/i }));
    expect(cancelQueued).toHaveBeenCalledWith('queued-1');
  });

  it('offers thread recovery when the selected thread is not in this project', () => {
    const onPickThread = vi.fn();
    const onNewThread = vi.fn();
    render(
      <ThreadTranscript
        thread={thread({ threadId: 'missing', unavailable: true })}
        onPickThread={onPickThread}
        onNewThread={onNewThread}
      />,
    );

    expect(screen.getByText(/This thread is not in this project/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Choose thread' }));
    fireEvent.click(screen.getByRole('button', { name: 'New thread' }));
    expect(onPickThread).toHaveBeenCalledTimes(1);
    expect(onNewThread).toHaveBeenCalledTimes(1);
  });

  it('shows a loading state before an empty thread resolves', () => {
    render(
      <ThreadTranscript
        thread={thread({ loading: true })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    expect(screen.getByText('Loading thread…')).toBeInTheDocument();
  });

  it('shows an error with retry instead of an empty state', () => {
    const refresh = vi.fn().mockResolvedValue(undefined);
    render(
      <ThreadTranscript
        thread={thread({ error: 'backend offline', refresh })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    expect(screen.getByRole('alert')).toHaveTextContent('backend offline');
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  it('renders running work and the queued tail honestly', () => {
    render(
      <ThreadTranscript
        thread={thread({
          running: true,
          liveTool: 'run_command',
          messages: [
            { id: 'u1', role: 'user', content: 'Build it', timestamp: 1, sessionId: 's1', status: 'done' },
            { id: 'a1', role: 'assistant', content: '', timestamp: 2, sessionId: 's1', status: 'running', live: true },
          ],
        })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    expect(screen.getByText('Working · run_command')).toBeInTheDocument();
    expect(screen.queryByText(/run failed/)).toBeNull();
  });

  it('bounds a 2,000-message thread to a tail window and reveals earlier rows on demand', () => {
    const messages = Array.from({ length: 2000 }, (_, index) => ({
      id: `m${index}`,
      role: (index % 2 === 0 ? 'user' : 'assistant') as 'user' | 'assistant',
      content: `Message ${index}`,
      timestamp: index,
      sessionId: 's1',
      status: 'done' as const,
    }));
    const { container } = render(
      <ThreadTranscript
        thread={thread({ messages })}
        onPickThread={() => {}}
        onNewThread={() => {}}
      />,
    );

    // The first paint is bounded, and it is the tail (the part sticky scroll
    // follows), not an arbitrary head.
    expect(container.querySelectorAll('.haru-thread-turn')).toHaveLength(80);
    expect(screen.getByText('Message 1999')).toBeInTheDocument();
    expect(screen.queryByText('Message 0')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /Show 80 earlier messages/i }));
    expect(container.querySelectorAll('.haru-thread-turn')).toHaveLength(160);
    expect(screen.getByText('Message 1919')).toBeInTheDocument();
    expect(screen.queryByText('Message 0')).toBeNull();
  });
});
