import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import ProviderAccountCard from '../ProviderAccountCard';
import type { ProviderAuthState } from '../../../lib/api/providerAuth';

const { statusMock, startMock, pollMock, respondMock, cancelMock, logoutMock } = vi.hoisted(() => ({
  statusMock: vi.fn(),
  startMock: vi.fn(),
  pollMock: vi.fn(),
  respondMock: vi.fn(),
  cancelMock: vi.fn(),
  logoutMock: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }));
vi.mock('../../chat/copy', () => ({ copyText: vi.fn().mockResolvedValue(true) }));
vi.mock('../../../lib/api/providerAuth', () => ({
  providerAuthStatus: () => statusMock(),
  providerAuthStart: (provider: string, methodId?: string) => startMock(provider, methodId),
  providerAuthPoll: (provider: string, flowId: string) => pollMock(provider, flowId),
  providerAuthRespond: (
    provider: string,
    flowId: string,
    interactionId: string,
    response: unknown,
  ) => respondMock(provider, flowId, interactionId, response),
  providerAuthCancel: (provider: string, flowId: string) => cancelMock(provider, flowId),
  providerAuthLogout: (provider: string) => logoutMock(provider),
}));

const deviceMethod = {
  id: 'device',
  name: 'OpenCode account',
  description: 'Sign in with the OpenCode account.',
  kind: 'device' as const,
  fields: [],
  can_remove: false,
  account_email: null,
};

const apiKeyMethod = {
  id: 'api-key',
  name: 'OpenCode Go API key',
  description: 'Paste a Go API key.',
  kind: 'api_key' as const,
  fields: [{ name: 'api_key', label: 'API key', secret: true }],
  can_remove: true,
  account_email: null,
};

function state(overrides: Partial<ProviderAuthState> = {}): ProviderAuthState {
  return {
    instance_id: 'opencode',
    phase: 'idle',
    flow_id: null,
    authorization_url: null,
    message: null,
    methods: [deviceMethod],
    interaction: null,
    account: null,
    ...overrides,
  };
}

describe('ProviderAccountCard', () => {
  beforeEach(() => {
    localStorage.clear();
    statusMock.mockReset();
    startMock.mockReset();
    pollMock.mockReset();
    respondMock.mockReset();
    cancelMock.mockReset();
    logoutMock.mockReset();
  });

  it('shows a signed-in account without exposing a token', async () => {
    statusMock.mockResolvedValue(state({ phase: 'succeeded', account: 'person@example.com' }));
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" />);
    expect(await screen.findByText('person@example.com')).toBeInTheDocument();
    expect(screen.getByText('Connected')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'disconnect' })).toBeInTheDocument();
  });

  it('starts the device flow and renders the one-time code', async () => {
    statusMock.mockResolvedValue(state());
    startMock.mockResolvedValue(
      state({
        phase: 'waiting',
        flow_id: 'flow-1',
        interaction: {
          type: 'device_code',
          id: 'device',
          url: 'https://example.com/device',
          user_code: 'ABCD-EFGH',
        },
      }),
    );
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" />);
    const signIn = await screen.findByTestId('provider-account-signin');
    fireEvent.click(signIn);
    expect(await screen.findByTestId('provider-account-code')).toHaveTextContent('ABCD-EFGH');
    expect(startMock).toHaveBeenCalledWith('opencode', 'device');
  });

  it('cancels a waiting flow and asks the backend, not local state, to settle it', async () => {
    statusMock.mockResolvedValue(state());
    startMock.mockResolvedValue(
      state({
        phase: 'waiting',
        flow_id: 'flow-1',
        interaction: {
          type: 'device_code',
          id: 'device',
          url: 'https://example.com/device',
          user_code: 'ABCD-EFGH',
        },
      }),
    );
    cancelMock.mockResolvedValue(state({ phase: 'cancelled', flow_id: 'flow-1' }));
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" />);
    fireEvent.click(await screen.findByTestId('provider-account-signin'));
    await screen.findByTestId('provider-account-code');
    fireEvent.click(screen.getByRole('button', { name: 'cancel' }));
    await waitFor(() => expect(cancelMock).toHaveBeenCalledWith('opencode', 'flow-1'));
    await waitFor(() => expect(screen.getByTestId('provider-account-phase')).toHaveTextContent('Cancelled'));
  });

  it('disconnects through the provider command', async () => {
    statusMock.mockResolvedValue(state({ phase: 'succeeded', account: 'person@example.com' }));
    logoutMock.mockResolvedValue(state());
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" />);
    fireEvent.click(await screen.findByRole('button', { name: 'disconnect' }));
    await waitFor(() => expect(logoutMock).toHaveBeenCalledWith('opencode'));
    await waitFor(() => expect(screen.getByTestId('provider-account-phase')).toHaveTextContent('Not connected'));
  });

  it('submits an API key through the provider flow without keeping it in local state', async () => {
    statusMock.mockResolvedValue(state({ methods: [apiKeyMethod] }));
    startMock.mockResolvedValue(
      state({
        phase: 'waiting',
        flow_id: 'flow-1',
        methods: [apiKeyMethod],
        interaction: {
          type: 'credentials',
          id: 'flow-1:credentials',
          fields: [{ name: 'api_key', label: 'API key', secret: true }],
        },
      }),
    );
    respondMock.mockResolvedValue(
      state({
        phase: 'succeeded',
        flow_id: 'flow-1',
        methods: [apiKeyMethod],
        account: 'OpenCode Go API key',
      }),
    );
    render(<ProviderAccountCard provider="opencode-go" accentHex="#5b8def" />);
    fireEvent.click(await screen.findByTestId('provider-account-signin'));
    const input = await screen.findByTestId('provider-account-credential-api_key');
    expect(input).toHaveAttribute('type', 'password');
    fireEvent.change(input, { target: { value: 'oc_secret_key' } });
    fireEvent.click(screen.getByTestId('provider-account-submit'));

    await waitFor(() =>
      expect(respondMock).toHaveBeenCalledWith(
        'opencode-go',
        'flow-1',
        'flow-1:credentials',
        { type: 'credentials', values: { api_key: 'oc_secret_key' } },
      ),
    );
    expect(await screen.findByText('OpenCode Go API key')).toBeInTheDocument();
    expect(screen.getByText('Connected')).toBeInTheDocument();
  });

  it('can cancel an API-key flow before submitting anything', async () => {
    statusMock.mockResolvedValue(state({ methods: [apiKeyMethod] }));
    startMock.mockResolvedValue(
      state({
        phase: 'waiting',
        flow_id: 'flow-1',
        methods: [apiKeyMethod],
        interaction: {
          type: 'credentials',
          id: 'flow-1:credentials',
          fields: [{ name: 'api_key', label: 'API key', secret: true }],
        },
      }),
    );
    cancelMock.mockResolvedValue(
      state({ phase: 'cancelled', flow_id: 'flow-1', methods: [apiKeyMethod] }),
    );
    render(<ProviderAccountCard provider="opencode-go" accentHex="#5b8def" />);
    fireEvent.click(await screen.findByTestId('provider-account-signin'));
    await screen.findByTestId('provider-account-credential-api_key');
    fireEvent.click(screen.getByRole('button', { name: 'cancel' }));
    await waitFor(() => expect(cancelMock).toHaveBeenCalledWith('opencode-go', 'flow-1'));
    expect(respondMock).not.toHaveBeenCalled();
  });

  it('surfaces a backend refusal instead of pretending the flow started', async () => {
    statusMock.mockResolvedValue(state());
    startMock.mockRejectedValue(new Error('The provider could not be reached.'));
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" />);
    fireEvent.click(await screen.findByTestId('provider-account-signin'));
    expect(await screen.findByRole('alert')).toHaveTextContent('could not be reached');
  });

  it('hides repeated branding and explains a cancelled flow when embedded', async () => {
    statusMock.mockResolvedValue(state());
    startMock.mockResolvedValue(
      state({
        phase: 'waiting',
        flow_id: 'flow-1',
        interaction: {
          type: 'device_code',
          id: 'device',
          url: 'https://example.com/device',
          user_code: 'ABCD-EFGH',
        },
      }),
    );
    cancelMock.mockResolvedValue(
      state({
        phase: 'cancelled',
        flow_id: 'flow-1',
        message: 'stale provider detail that should not be treated as a next step',
      }),
    );
    render(<ProviderAccountCard provider="opencode" accentHex="#5b8def" showHeading={false} />);
    expect(screen.queryByText('OpenCode account', { exact: true })).toBeNull();
    fireEvent.click(await screen.findByTestId('provider-account-signin'));
    await screen.findByTestId('provider-account-code');
    fireEvent.click(screen.getByRole('button', { name: 'cancel' }));
    expect(await screen.findByText('Connection cancelled. No credential was saved.')).toBeInTheDocument();
    expect(screen.queryByText(/stale provider detail/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Start again' })).toBeInTheDocument();
  });

  it('can hide duplicate method copy while keeping the action', async () => {
    statusMock.mockResolvedValue(state({ methods: [apiKeyMethod] }));
    render(
      <ProviderAccountCard
        provider="opencode-go"
        accentHex="#5b8def"
        showHeading={false}
        showMethodDescription={false}
      />,
    );
    expect(await screen.findByTestId('provider-account-signin')).toBeInTheDocument();
    expect(screen.queryByText('Paste a Go API key.')).toBeNull();
  });
});
