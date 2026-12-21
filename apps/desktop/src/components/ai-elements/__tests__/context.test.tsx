import { describe, expect, it, vi, afterEach } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ContextUsage, type ContextSnapshot } from '../context';
import { invoke } from '@tauri-apps/api/core';
import { useStore } from '../../../store';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

describe('ContextUsage', () => {
  it('renders segmented breakdown and switchable Tools / History tabs without exposing system prompt text', () => {
    const snapshot: ContextSnapshot = {
      turn: 3,
      model: 'claude-sonnet-4-5',
      context_window: 200_000,
      last_cached_tokens: 12_000,
      system_prompt_chars: 52,
      sections: [
        { id: 'system_base', label: 'Instructions & Tool Playbook', chars: 4000, tokens_est: 1000 },
        { id: 'tools', label: 'Loaded Tool Schemas', chars: 8000, tokens_est: 2000 },
        { id: 'history', label: 'Conversation History', chars: 12000, tokens_est: 3000 },
      ],
      loaded_tools: {
        total: 2,
        deferred_loaded: ['browser_snapshot'],
        names: ['view_file', 'browser_snapshot'],
      },
      history_count: 2,
      messages: [
        { index: 0, role: 'user', chars: 40, tokens_est: 10, preview: 'Inspect Button.tsx' },
        { index: 1, role: 'assistant', chars: 120, tokens_est: 30, preview: 'Reading Button.tsx' },
      ],
    };

    render(
      <ContextUsage
        used={24_000}
        output={800}
        modelId="claude-sonnet-4-5"
        snapshot={snapshot}
      />,
    );

    expect(document.querySelectorAll('.haru-context-pixel')).toHaveLength(48);
    expect(document.querySelectorAll('.haru-context-pixel[data-lit]')).toHaveLength(6);

    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    expect(screen.getByText('Instructions & Tool Playbook')).toBeInTheDocument();
    expect(screen.getByText(/12.0k cached/)).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: 'Prompt' })).toBeNull();

    fireEvent.click(screen.getByRole('tab', { name: 'Tools' }));
    expect(screen.getByText('browser_snapshot')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: 'History' }));
    expect(screen.getByText('Inspect Button.tsx')).toBeInTheDocument();
  });

  it('uses the active run limits and ignores a delayed report from the previous run', async () => {
    let resolvePreviousReport: (report: ContextSnapshot) => void = () => undefined;
    vi.mocked(invoke).mockReturnValueOnce(new Promise<ContextSnapshot>((resolve) => {
      resolvePreviousReport = resolve;
    }));
    const { rerender } = render(
      <ContextUsage used={24_000} dir="project" threadId="thread" sessionId="old" modelId="old-model" />,
    );
    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    expect(invoke).toHaveBeenCalledWith('harness_context_report', {
      dir: 'project', threadId: 'thread', sessionId: 'old', model: 'old-model',
    });

    const snapshot: ContextSnapshot = {
      session_id: 'new',
      provider: 'opencode-go',
      model: 'actual-model',
      context_window: 400_000,
      context_window_estimated: false,
    };
    rerender(
      <ContextUsage
        used={24_000}
        dir="project"
        threadId="thread"
        sessionId="new"
        modelId="stale-model"
        snapshot={snapshot}
      />,
    );
    await act(async () => {
      resolvePreviousReport({ session_id: 'old', model: 'old-model', context_window: 32_000 });
    });

    expect(screen.getByRole('button', { name: 'Context usage: 6%' })).toBeInTheDocument();
    expect(screen.getByText('actual-model')).toBeInTheDocument();
    expect(screen.getByText(/opencode-go/)).toBeInTheDocument();
    expect(screen.getByText('of 400k tokens')).toBeInTheDocument();
  });
});

describe('ContextUsage preview wiring', () => {
  const baseProfile = useStore.getState().profile;

  afterEach(() => {
    useStore.setState({ profile: baseProfile });
    vi.mocked(invoke).mockReset();
  });

  function selectModel(model: string, provider: string) {
    useStore.setState({
      profile: { ...useStore.getState().profile, aiModel: model, aiEditApiProvider: provider },
    });
  }

  it('previews the selected provider and its known window when they differ from the run', () => {
    selectModel('gpt-6-luna', 'opencode-go');
    const snapshot: ContextSnapshot = {
      session_id: 'live',
      model: 'gpt-5.1-codex',
      provider: 'opencode',
      context_window: 300_000,
      context_window_estimated: false,
      last_prompt_tokens: 24_000,
    };

    render(
      <ContextUsage
        dir="project"
        threadId="thread"
        sessionId="live"
        modelId="gpt-5.1-codex"
        runProvider="opencode"
        snapshot={snapshot}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    expect(screen.getByText(/opencode-go/)).toBeInTheDocument();
    expect(screen.getByText(/Selected for the next run/)).toBeInTheDocument();
    expect(screen.getByText('of 400k tokens')).toBeInTheDocument();
    expect(screen.queryByText('of 300k tokens')).toBeNull();
  });

  it('invalidates a report fetched before a provider-only switch', async () => {
    let resolveSecond: (report: ContextSnapshot) => void = () => undefined;
    vi.mocked(invoke)
      .mockResolvedValueOnce({
        session_id: 's1',
        model: 'gpt-5.1-codex',
        provider: 'openai',
        context_window: 111_000,
        context_window_estimated: false,
        last_prompt_tokens: 10_000,
      })
      .mockReturnValueOnce(new Promise<ContextSnapshot>((resolve) => {
        resolveSecond = resolve;
      }));
    selectModel('gpt-5.1-codex', 'openai');

    render(<ContextUsage dir="project" threadId="thread" sessionId="s1" modelId="gpt-5.1-codex" />);
    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    await waitFor(() => expect(screen.getByText('of 111k tokens')).toBeInTheDocument());
    expect(invoke).toHaveBeenLastCalledWith(
      'harness_context_report',
      expect.objectContaining({ provider: 'openai' }),
    );

    act(() => selectModel('gpt-5.1-codex', 'opencode-go'));

    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(invoke).toHaveBeenLastCalledWith(
      'harness_context_report',
      expect.objectContaining({ provider: 'opencode-go' }),
    );
    // The old provider's report must not survive the switch.
    expect(screen.queryByText('of 111k tokens')).toBeNull();

    await act(async () => {
      resolveSecond({
        session_id: 's1',
        model: 'gpt-5.1-codex',
        provider: 'opencode-go',
        context_window: 128_000,
        context_window_estimated: true,
      });
    });
  });

  it('keeps a non-estimated report window authoritative for the same model/provider', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      session_id: 's1',
      model: 'gpt-5.1-codex',
      provider: 'opencode',
      context_window: 222_000,
      context_window_estimated: false,
    });
    selectModel('gpt-5.1-codex', 'opencode');

    render(
      <ContextUsage
        dir="project"
        threadId="thread"
        sessionId="s1"
        modelId="gpt-5.1-codex"
        runProvider="opencode"
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    await waitFor(() => expect(screen.getByText('of 222k tokens')).toBeInTheDocument());
    // The bundled 300k entry must not override the provider-scoped report.
    expect(screen.queryByText('of 300k tokens')).toBeNull();
  });

  it('prefers a known window over the report estimated fallback', async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      session_id: 's1',
      model: 'gpt-6-luna',
      provider: 'opencode-go',
      context_window: 128_000,
      context_window_estimated: true,
    });
    selectModel('gpt-6-luna', 'opencode-go');

    render(
      <ContextUsage
        dir="project"
        threadId="thread"
        sessionId="s1"
        modelId="gpt-6-luna"
        runProvider="opencode-go"
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: /Context usage/ }));
    await waitFor(() => expect(screen.getByText('of 400k tokens')).toBeInTheDocument());
    expect(screen.queryByText('of ~128.0k tokens')).toBeNull();
  });
});
