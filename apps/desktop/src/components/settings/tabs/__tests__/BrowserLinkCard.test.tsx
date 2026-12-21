import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { statusMock, beginMock, pollMock, cancelMock, unlinkMock, openUrlMock, writeText } = vi.hoisted(() => ({
  statusMock: vi.fn(),
  beginMock: vi.fn(),
  pollMock: vi.fn(),
  cancelMock: vi.fn(),
  unlinkMock: vi.fn(),
  openUrlMock: vi.fn(),
  writeText: vi.fn(),
}));

vi.mock('../../../../lib/api/aethlon', () => ({
  aethlonLinkStatus: statusMock,
  aethlonLinkBegin: beginMock,
  aethlonLinkPoll: pollMock,
  aethlonLinkCancel: cancelMock,
  aethlonUnlink: unlinkMock,
  alephDashboardDevicesUrl: (linkUrl?: string | null) => {
    let base = 'https://aleph.aethlon.xyz';
    if (linkUrl) {
      try {
        base = new URL(linkUrl).origin;
      } catch {
        /* default */
      }
    }
    return `${base}/dashboard/devices`;
  },
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: openUrlMock,
}));

vi.mock('qrcode.react', () => ({
  QRCodeSVG: ({ value }: { value: string }) => <svg data-testid="remote-pairing-qr" data-value={value} />,
}));

import BrowserLinkCard from '../BrowserLinkCard';

const UNLINKED = {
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

const LINKED = {
  linked: true,
  pending: null,
  device_name: 'Studio PC',
  relay_url: 'https://relay.aethlon.xyz',
  relay_device_id: 'relay-1234567890abcdef',
  dashboard_device_id: 'dash-1',
  connection: 'connected',
  service_registered: true,
  daemon_running: true,
  last_error: null,
};

const PENDING = {
  code: 'K7M2-QX9P',
  expires_at: new Date(Date.now() + 10 * 60 * 1000).toISOString(),
  link_url: 'https://aleph.aethlon.xyz/link?code=K7M2-QX9P',
};

beforeEach(() => {
  statusMock.mockReset().mockResolvedValue(UNLINKED);
  beginMock.mockReset().mockResolvedValue(PENDING);
  pollMock.mockReset().mockResolvedValue({ ...UNLINKED, pending: PENDING });
  cancelMock.mockReset().mockResolvedValue(undefined);
  unlinkMock.mockReset().mockResolvedValue(undefined);
  openUrlMock.mockReset().mockResolvedValue(undefined);
  writeText.mockReset().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
});

describe('Aleph account linking card', () => {
  it('creates a code, shows a local QR for only link_url, copies the code and cancels', async () => {
    render(<BrowserLinkCard />);

    expect(await screen.findByRole('heading', { name: 'Link this device to Aleph' })).toBeInTheDocument();
    expect(screen.getByText(/Create a linking code, then approve it in the Aleph dashboard/i)).toBeInTheDocument();

    const name = screen.getByLabelText('Device name');
    fireEvent.change(name, { target: { value: 'Studio PC' } });
    fireEvent.click(screen.getByRole('button', { name: /Create linking code/i }));

    await waitFor(() => expect(beginMock).toHaveBeenCalledWith('Studio PC'));
    expect(await screen.findByTestId('aleph-link-code')).toHaveTextContent('K7M2-QX9P');

    const qr = screen.getByTestId('remote-pairing-qr');
    expect(qr).toHaveAttribute('data-value', PENDING.link_url);
    expect(qr.getAttribute('data-value')).not.toMatch(/token|secret/i);
    expect(screen.getByText(/Waiting for approval/i)).toBeInTheDocument();
    expect(screen.getByText(/Expires in/i)).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Copy code/i }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(PENDING.code));

    fireEvent.click(screen.getByRole('button', { name: /Open dashboard to approve/i }));
    await waitFor(() => expect(openUrlMock).toHaveBeenCalledWith(PENDING.link_url));

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => expect(cancelMock).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByTestId('aleph-link-code')).not.toBeInTheDocument());
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
  });

  it('polls while pending and switches to the linked state on approval', async () => {
    pollMock.mockResolvedValueOnce(LINKED);
    render(<BrowserLinkCard />);

    await screen.findByRole('heading', { name: 'Link this device to Aleph' });
    fireEvent.click(screen.getByRole('button', { name: /Create linking code/i }));
    await screen.findByTestId('aleph-link-code');

    expect(await screen.findByRole('heading', { name: 'Studio PC' }, { timeout: 4500 })).toBeInTheDocument();
    expect(screen.getByText('Connected')).toBeInTheDocument();
    expect(screen.getByText('Registered')).toBeInTheDocument();
    expect(screen.getByText(/Running on 127\.0\.0\.1:4318/)).toBeInTheDocument();
    expect(screen.getByText(/relay-12/)).toBeInTheDocument();
    expect(screen.queryByTestId('aleph-link-code')).not.toBeInTheDocument();
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
  });

  it('shows denied errors and hides the code and QR', async () => {
    pollMock.mockRejectedValueOnce(new Error('The linking request was denied.'));
    render(<BrowserLinkCard />);

    await screen.findByRole('heading', { name: 'Link this device to Aleph' });
    fireEvent.click(screen.getByRole('button', { name: /Create linking code/i }));
    await screen.findByTestId('aleph-link-code');

    expect(await screen.findByRole('alert', {}, { timeout: 4500 })).toHaveTextContent(/denied/i);
    expect(screen.queryByTestId('aleph-link-code')).not.toBeInTheDocument();
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
  });

  it('hides the code and QR when the code expires', async () => {
    beginMock.mockResolvedValueOnce({
      ...PENDING,
      expires_at: new Date(Date.now() - 1000).toISOString(),
    });
    render(<BrowserLinkCard />);

    await screen.findByRole('heading', { name: 'Link this device to Aleph' });
    fireEvent.click(screen.getByRole('button', { name: /Create linking code/i }));

    expect(await screen.findByRole('alert')).toHaveTextContent(/expired/i);
    expect(screen.queryByTestId('aleph-link-code')).not.toBeInTheDocument();
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
  });

  it('shows linked device status and unlinks after confirmation', async () => {
    statusMock.mockResolvedValueOnce(LINKED).mockResolvedValue(UNLINKED);
    render(<BrowserLinkCard />);

    expect(await screen.findByRole('heading', { name: 'Studio PC' })).toBeInTheDocument();
    expect(screen.queryByTestId('remote-pairing-qr')).not.toBeInTheDocument();
    expect(screen.queryByTestId('aleph-link-code')).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Manage in dashboard/i }));
    await waitFor(() =>
      expect(openUrlMock).toHaveBeenCalledWith('https://aleph.aethlon.xyz/dashboard/devices'),
    );

    fireEvent.click(screen.getByRole('button', { name: /Unlink this device/i }));
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(/Unlink this device\?/i)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole('button', { name: /Unlink this device/i }));

    await waitFor(() => expect(unlinkMock).toHaveBeenCalled());
    await waitFor(() =>
      expect(screen.getByRole('heading', { name: 'Link this device to Aleph' })).toBeInTheDocument(),
    );
  });
});
