import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import ProvidersTab from '../tabs/ProvidersTab';
import type { ProviderInfo } from '../../../lib/api/providers';

const { listMock, testMock, logoutMock, clearMock } = vi.hoisted(() => ({
  listMock: vi.fn(),
  testMock: vi.fn(),
  logoutMock: vi.fn(),
  clearMock: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('../../../lib/api/cache', () => ({
  cached: (_key: string, _ttl: number, load: () => Promise<unknown>) => load(),
  invalidateCache: vi.fn(),
}));
vi.mock('../../../lib/api/providers', () => ({
  providerList: () => listMock(),
  providerTest: (provider: string) => testMock(provider),
  providerClear: (provider: string) => clearMock(provider),
  providerGet: vi.fn(),
  providerDetect: vi.fn(),
  providerSaveConfig: vi.fn(),
  invalidateProviderModelCatalog: vi.fn(),
  providerIsUsable: (info: Pick<ProviderInfo, 'has_key' | 'availability'>) =>
    info.has_key && (info.availability ?? 'available') === 'available',
}));
vi.mock('../../../lib/api/providerAuth', () => ({
  providerAuthLogout: (provider: string) => logoutMock(provider),
}));

const rows: ProviderInfo[] = [
  {
    provider: 'openai',
    name: 'OpenAI',
    has_key: true,
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-5.6-sol',
    availability: 'available',
  },
  {
    provider: 'commandcode',
    name: 'Command Code',
    has_key: true,
    base_url: 'https://api.commandcode.ai/provider/v1',
    model: 'deepseek/deepseek-v4.1-flash',
    availability: 'models_unavailable',
    availability_reason: 'plan_upgrade_required',
  },
];

describe('ProvidersTab', () => {
  beforeEach(() => {
    listMock.mockReset();
    testMock.mockReset();
    logoutMock.mockReset();
    clearMock.mockReset();
    listMock.mockResolvedValue(rows);
    testMock.mockResolvedValue({
      ok: false,
      latency_ms: 12,
      error: 'Provider API access is not included in this plan. Add credits or upgrade to GOAT.',
      availability: 'models_unavailable',
      availability_reason: 'plan_upgrade_required',
    });
    logoutMock.mockResolvedValue({});
    clearMock.mockResolvedValue(undefined);
  });

  it('shows the plan-blocked Command Code state with official next actions', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    await screen.findByRole('button', { name: /Command Code/ });
    fireEvent.click(screen.getByRole('button', { name: /Command Code/ }));

    await waitFor(() =>
      expect(screen.getAllByText('Connected · Models unavailable').length).toBeGreaterThan(0),
    );
    expect(
      screen.getByText(/Add credits or upgrade to GOAT/),
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Open billing/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Open API keys/ })).toBeInTheDocument();
    expect(screen.getByTestId('provider-test-commandcode')).toHaveTextContent('Retest');
  });

  it('retests through the backend and refreshes the row', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    await screen.findByRole('button', { name: /Command Code/ });
    fireEvent.click(screen.getByRole('button', { name: /Command Code/ }));
    fireEvent.click(await screen.findByTestId('provider-test-commandcode'));
    await waitFor(() => expect(testMock).toHaveBeenCalledWith('commandcode'));
    expect(listMock).toHaveBeenCalledTimes(2);
  });

  it('disconnects through the auth driver for a provider that has one', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    await screen.findByRole('button', { name: /Command Code/ });
    fireEvent.click(screen.getByRole('button', { name: /Command Code/ }));
    fireEvent.click(await screen.findByTestId('provider-disconnect-commandcode'));
    await waitFor(() => expect(logoutMock).toHaveBeenCalledWith('commandcode'));
  });

  it('filters the selector and keeps usable/attention status text readable', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    const nav = await screen.findByRole('navigation', { name: 'Providers' });
    await waitFor(() => expect(within(nav).getByText('Ready')).toBeInTheDocument());
    expect(within(nav).getByText('Needs attention')).toBeInTheDocument();

    fireEvent.change(screen.getByRole('searchbox', { name: 'Search providers' }), {
      target: { value: 'command' },
    });
    expect(within(nav).getByRole('button', { name: /Command Code/ })).toBeInTheDocument();
    expect(within(nav).queryByRole('button', { name: /OpenAI/ })).toBeNull();
    expect(screen.queryByText(/No providers match/i)).not.toBeInTheDocument();
  });

  it('shows a single provider title in the selected detail pane', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    await screen.findByRole('button', { name: /OpenAI/ });
    const detail = document.querySelector('.haru-provider-detail');
    expect(detail).not.toBeNull();
    expect(within(detail as HTMLElement).getAllByRole('heading', { name: 'OpenAI' })).toHaveLength(1);
  });

  it('shows a custom endpoint as connected rather than re-opening the connect form', async () => {
    listMock.mockResolvedValue([
      ...rows,
      {
        provider: 'custom',
        name: 'Local gateway',
        has_key: true,
        base_url: 'http://127.0.0.1:1234/v1',
        model: 'qwen2.5-coder-32b-instruct',
        availability: 'available',
      },
    ]);
    render(<ProvidersTab setProfile={vi.fn()} />);
    fireEvent.click(await screen.findByRole('button', { name: /Local gateway/ }));
    expect(await screen.findByTestId('provider-test-custom')).toBeInTheDocument();
    expect(screen.getByTestId('provider-disconnect-custom')).toBeInTheDocument();
    expect(screen.queryByLabelText('API base URL')).toBeNull();
  });

  it('lists Fireworks AI and selects it with its key description', async () => {
    render(<ProvidersTab setProfile={vi.fn()} />);
    fireEvent.click(await screen.findByRole('button', { name: /Fireworks AI/ }));
    const detail = document.querySelector('.haru-provider-detail');
    expect(detail).not.toBeNull();
    expect(within(detail as HTMLElement).getByRole('heading', { name: 'Fireworks AI' })).toBeInTheDocument();
    expect(within(detail as HTMLElement).getByText(/Fireworks API key/)).toBeInTheDocument();
  });
});
