import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const {
  statusMock,
  startMock,
  stopMock,
  listMock,
  createMock,
  revokeMock,
  aethlonStatusMock,
  writeText,
} = vi.hoisted(() => ({
  statusMock: vi.fn(),
  startMock: vi.fn(),
  stopMock: vi.fn(),
  listMock: vi.fn(),
  createMock: vi.fn(),
  revokeMock: vi.fn(),
  aethlonStatusMock: vi.fn(),
  writeText: vi.fn(),
}));

vi.mock('../../../../lib/api/remote', () => ({
  remoteServerStatus: statusMock,
  remoteServerStart: startMock,
  remoteServerStop: stopMock,
  remotePairCreate: createMock,
  remotePairList: listMock,
  remotePairRevoke: revokeMock,
}));

vi.mock('../../../../lib/api/aethlon', () => ({
  ALEPH_DASHBOARD_URL: 'https://aleph.aethlon.xyz',
  aethlonLinkStatus: aethlonStatusMock,
  aethlonLinkBegin: vi.fn(),
  aethlonLinkPoll: vi.fn(),
  aethlonLinkCancel: vi.fn(),
  aethlonUnlink: vi.fn(),
  alephDashboardDevicesUrl: () => 'https://aleph.aethlon.xyz/dashboard/devices',
}));

vi.mock('qrcode.react', () => ({
  QRCodeSVG: ({ value }: { value: string }) => <svg data-testid="remote-pairing-qr" data-value={value} />,
}));

import RemoteTab from '../RemoteTab';

const STATUS = {
  running: true,
  listen_addr: '127.0.0.1:4318',
  active_sessions: 0,
  base_url: 'http://127.0.0.1:4318',
  remote_console: 'http://127.0.0.1:4318/remote',
  lan_enabled: false,
  lan_url: null,
  lan_console: null,
};

const AETHLEON_UNLINKED = {
  linked: false,
  pending: null,
  device_name: null,
  relay_url: null,
  relay_device_id: null,
  dashboard_device_id: null,
  connection: 'disconnected',
  service_registered: false,
  daemon_running: false,
  last_error: null,
};

const PAIRING = {
  client: {
    id: 'remote-fixture',
    label: 'SIM-phone',
    token_hint: 'fixture',
    created_at_ms: 0,
    last_seen_at_ms: null,
    revoked_at_ms: null,
  },
  token: 'haru_remote_fixture_token',
};

const LINK = 'http://127.0.0.1:4318/remote#token=haru_remote_fixture_token';

beforeEach(() => {
  statusMock.mockReset().mockResolvedValue(STATUS);
  startMock.mockReset().mockResolvedValue(STATUS);
  stopMock.mockReset().mockResolvedValue(undefined);
  listMock.mockReset().mockResolvedValue([]);
  createMock.mockReset().mockResolvedValue(PAIRING);
  revokeMock.mockReset().mockResolvedValue(undefined);
  aethlonStatusMock.mockReset().mockResolvedValue(AETHLEON_UNLINKED);
  writeText.mockReset().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
});

describe('RemoteTab', () => {
  it('shows the Aleph account card as the primary surface with local tokens under Advanced', async () => {
    render(<RemoteTab />);

    expect(await screen.findByRole('heading', { name: 'Link this device to Aleph' })).toBeInTheDocument();
    const advanced = screen.getByText(/Advanced · Local API tokens for CLI & scripts/i).closest('details');
    expect(advanced).not.toBeNull();
    expect(advanced).not.toHaveAttribute('open');
    expect(screen.getByText(/Local-only pairing tokens/i)).toBeInTheDocument();
  });

  it('reveals the local-only QR with the same link the copy action uses', async () => {
    render(<RemoteTab />);

    const name = await screen.findByPlaceholderText('Phone, laptop, CI…');
    fireEvent.change(name, { target: { value: 'SIM-phone' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create token' }));

    expect(await screen.findByText(/Local token for SIM-phone/i)).toBeInTheDocument();
    expect(screen.getByTestId('remote-pairing-qr')).toHaveAttribute('data-value', LINK);
    expect(screen.getByText(/Shown once/i)).toBeInTheDocument();
    expect(screen.getByText(/stay valid until you revoke/i)).toBeInTheDocument();
    expect(screen.getByText('Local-only QR')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Copy link/i }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(LINK));

    fireEvent.click(screen.getByRole('button', { name: /Copy token/i }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(PAIRING.token));
  });

  it('revokes the freshly created local pairing from the reveal card', async () => {
    render(<RemoteTab />);

    const name = await screen.findByPlaceholderText('Phone, laptop, CI…');
    fireEvent.change(name, { target: { value: 'SIM-phone' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create token' }));
    await screen.findByText(/Local token for SIM-phone/i);

    fireEvent.click(screen.getByRole('button', { name: 'Revoke' }));

    await waitFor(() => expect(revokeMock).toHaveBeenCalledWith('remote-fixture'));
    await waitFor(() => expect(screen.queryByText(/Local token for SIM-phone/i)).not.toBeInTheDocument());
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
  });

  it('starts and stops local-only access from the advanced section', async () => {
    statusMock
      .mockReset()
      .mockResolvedValueOnce({ ...STATUS, running: false, remote_console: undefined, base_url: undefined })
      .mockResolvedValue(STATUS);
    render(<RemoteTab />);

    const start = await screen.findByRole('button', { name: 'Start local access' });
    expect(screen.getByRole('button', { name: 'Create token' })).toBeDisabled();
    fireEvent.click(start);
    await waitFor(() => expect(startMock).toHaveBeenCalledWith(4318, false));

    const stop = await screen.findByRole('button', { name: 'Stop access' });
    fireEvent.click(stop);
    await waitFor(() => expect(stopMock).toHaveBeenCalled());
  });
});
