import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const {
  discoverLocalMock,
  providerSetMock,
  botListMock,
  botCreateMock,
  botUpdateMock,
} = vi.hoisted(() => ({
  discoverLocalMock: vi.fn(),
  providerSetMock: vi.fn(),
  botListMock: vi.fn(),
  botCreateMock: vi.fn(),
  botUpdateMock: vi.fn(),
}));

vi.mock('../../../lib/transport', () => ({
  invoke: vi.fn().mockResolvedValue(null),
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock('../../../lib/api/providers', () => ({
  providerIsUsable: (info: { has_key: boolean; availability?: string }) =>
    info.has_key && (info.availability ?? 'available') === 'available',
  providerDiscoverExisting: vi.fn().mockResolvedValue([]),
  providerImportExisting: vi.fn(),
  providerDiscoverLocal: discoverLocalMock,
  providerSet: providerSetMock,
}));

vi.mock('../../../lib/api/bots', () => ({
  botList: botListMock,
  botCreate: botCreateMock,
  botUpdate: botUpdateMock,
}));

vi.mock('../../../components/settings/ProviderAccountCard', () => ({
  default: () => <div data-testid="provider-account-card" />,
}));

import FirstRunOnboarding from '../FirstRunOnboarding';
import { useStore } from '../../../store';

const provider = {
  provider: 'ollama',
  name: 'Ollama (local)',
  has_key: true,
  base_url: 'http://localhost:11434/v1',
  model: 'qwen3-coder:30b',
  availability: 'available' as const,
};

function noop() {}

beforeEach(() => {
  discoverLocalMock.mockReset();
  discoverLocalMock.mockResolvedValue([]);
  providerSetMock.mockReset();
  providerSetMock.mockResolvedValue(provider);
  botListMock.mockReset();
  botListMock.mockResolvedValue([]);
  botCreateMock.mockReset();
  botCreateMock.mockResolvedValue({ id: 'bot-1', name: 'Crew' });
  botUpdateMock.mockReset();
  botUpdateMock.mockResolvedValue({ id: 'bot-1', name: 'Crew' });
  useStore.setState({ themeMode: 'dark', darkThemeId: 'crew', theme: 'crew' });
});

describe('FirstRunOnboarding wizard', () => {
  it('walks through theme, model, crew and ready steps', async () => {
    const onContinue = vi.fn();
    const user = userEvent.setup();
    render(
      <FirstRunOnboarding
        providers={[provider]}
        onConnected={noop}
        onSkip={noop}
        onContinue={onContinue}
        onRetry={noop}
        onOpenSettings={noop}
      />,
    );

    expect(screen.getByRole('heading', { name: 'Make Aleph yours' })).toBeInTheDocument();
    expect(screen.getByRole('radiogroup', { name: 'Theme' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(await screen.findByRole('heading', { name: 'Connect a model' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(await screen.findByRole('heading', { name: 'Set up your first Crew' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Create crew & continue' }));
    await waitFor(() =>
      expect(botCreateMock).toHaveBeenCalledWith(
        expect.objectContaining({
          name: 'Crew',
          provider: 'ollama',
          model: 'qwen3-coder:30b',
        }),
      ),
    );
    expect(await screen.findByRole('heading', { name: "You're ready" })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Finish setup' }));
    expect(onContinue).toHaveBeenCalledTimes(1);
  });

  it('auto-detects and connects a local model when no provider is connected', async () => {
    discoverLocalMock.mockResolvedValue([
      {
        provider: 'ollama',
        label: 'Ollama (local)',
        base_url: 'http://localhost:11434/v1',
        latency_ms: 12,
        models: [
          {
            id: 'qwen3-coder:30b',
            name: 'Qwen3 Coder 30B',
            supports_thinking: false,
            thinking_levels: [],
          },
        ],
      },
    ]);
    const onConnected = vi.fn();
    render(
      <FirstRunOnboarding
        providers={[]}
        initialStep="model"
        onConnected={onConnected}
        onSkip={noop}
        onContinue={noop}
        onRetry={noop}
        onOpenSettings={noop}
      />,
    );

    expect(await screen.findByText('Ollama (local)')).toBeInTheDocument();
    await waitFor(() =>
      expect(providerSetMock).toHaveBeenCalledWith(
        'ollama',
        undefined,
        'http://localhost:11434/v1',
        'qwen3-coder:30b',
      ),
    );
    expect(onConnected).toHaveBeenCalled();
    expect(await screen.findByText(/Using Ollama \(local\)/)).toBeInTheDocument();
  });

  it('lets the crew step choose an icon, name, role and default workspace', async () => {
    const user = userEvent.setup();
    render(
      <FirstRunOnboarding
        providers={[provider]}
        initialStep="crew"
        onConnected={noop}
        onSkip={noop}
        onContinue={noop}
        onRetry={noop}
        onOpenSettings={noop}
      />,
    );

    await user.click(screen.getByRole('radio', { name: 'Use Coder icon' }));
    expect(screen.getByRole('radio', { name: 'Use Coder icon' })).toHaveAttribute('aria-checked', 'true');
    await user.clear(screen.getByLabelText('Crew name'));
    await user.type(screen.getByLabelText('Crew name'), 'Forge');
    await user.click(screen.getByRole('radio', { name: 'Builder role' }));
    expect((screen.getByLabelText('Crew role') as HTMLTextAreaElement).value).toContain(
      'Implements features and fixes',
    );
    expect(screen.getByLabelText('Crew project')).toHaveDisplayValue(
      /default - stored in Aleph, not tied to a repo/,
    );

    await user.click(screen.getByRole('button', { name: 'Create crew & continue' }));
    await waitFor(() =>
      expect(botCreateMock).toHaveBeenCalledWith(
        expect.objectContaining({
          name: 'Forge',
          avatar: 'crew-purple-coder',
          persona: expect.stringContaining('Implements features and fixes'),
        }),
      ),
    );
  });

  it('prefills an existing default Crew member on the crew step', async () => {
    botListMock.mockResolvedValue([
      { id: 'bot-crew', name: 'Crew', kind: 'general', persona: 'Old role', dir: '/repo' },
    ]);
    render(
      <FirstRunOnboarding
        providers={[provider]}
        initialStep="crew"
        onConnected={noop}
        onSkip={noop}
        onContinue={noop}
        onRetry={noop}
        onOpenSettings={noop}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'Create crew & continue' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith(
        'bot-crew',
        expect.objectContaining({ name: 'Crew', provider: 'ollama' }),
      ),
    );
    expect(await screen.findByRole('heading', { name: "You're ready" })).toBeInTheDocument();
  });
});
