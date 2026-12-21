import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  aethlonLinkBegin,
  aethlonLinkCancel,
  aethlonLinkPoll,
  aethlonLinkStatus,
  aethlonUnlink,
  alephDashboardDevicesUrl,
} from '../aethlon';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset().mockResolvedValue(null);
});

describe('aethlon link api', () => {
  it('invokes the five link commands with the expected args', async () => {
    invokeMock.mockResolvedValueOnce({
      code: 'K7M2-QX9P',
      expires_at: '2026-12-16T14:10:00.000Z',
      link_url: 'https://aleph.aethlon.xyz/link?code=K7M2-QX9P',
    });
    await expect(aethlonLinkBegin('Studio PC')).resolves.toEqual({
      code: 'K7M2-QX9P',
      expires_at: '2026-12-16T14:10:00.000Z',
      link_url: 'https://aleph.aethlon.xyz/link?code=K7M2-QX9P',
    });
    expect(invokeMock).toHaveBeenCalledWith('aethlon_link_begin', { deviceName: 'Studio PC' });

    invokeMock.mockResolvedValueOnce({ linked: true });
    await aethlonLinkPoll();
    expect(invokeMock).toHaveBeenLastCalledWith('aethlon_link_poll');

    invokeMock.mockResolvedValueOnce({ linked: false });
    await aethlonLinkStatus();
    expect(invokeMock).toHaveBeenLastCalledWith('aethlon_link_status');

    await aethlonLinkCancel();
    expect(invokeMock).toHaveBeenLastCalledWith('aethlon_link_cancel');

    await aethlonUnlink();
    expect(invokeMock).toHaveBeenLastCalledWith('aethlon_unlink');
  });

  it('normalizes snake_case and camelCase status payloads tolerantly', async () => {
    invokeMock.mockResolvedValueOnce({
      linked: true,
      pending: null,
      deviceName: 'Studio PC',
      relayUrl: 'https://relay.aethlon.xyz',
      relayDeviceId: 'relay-1234567890',
      dashboardDeviceId: 'dash-1',
      connection: 'connected',
      serviceRegistered: true,
      daemonRunning: true,
      lastError: null,
    });
    await expect(aethlonLinkStatus()).resolves.toEqual({
      linked: true,
      pending: null,
      device_name: 'Studio PC',
      relay_url: 'https://relay.aethlon.xyz',
      relay_device_id: 'relay-1234567890',
      dashboard_device_id: 'dash-1',
      connection: 'connected',
      service_registered: true,
      daemon_running: true,
      last_error: null,
    });

    invokeMock.mockResolvedValueOnce(null);
    await expect(aethlonLinkStatus()).resolves.toMatchObject({
      linked: false,
      pending: null,
      connection: 'disconnected',
      service_registered: false,
      daemon_running: false,
    });
  });

  it('derives the dashboard devices URL from the linking origin', () => {
    expect(alephDashboardDevicesUrl('http://localhost:3000/link?code=K7M2-QX9P')).toBe(
      'http://localhost:3000/dashboard/devices',
    );
    expect(alephDashboardDevicesUrl(null)).toBe('https://aleph.aethlon.xyz/dashboard/devices');
  });
});
