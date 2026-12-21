import { describe, expect, it } from 'vitest';
import type { DaemonStatus } from '../../api/system';
import {
  remoteConsoleUrl,
  remotePairingLink,
  remotePairingScope,
} from '../pairing';

function status(overrides: Partial<DaemonStatus> = {}): DaemonStatus {
  return {
    running: true,
    listen_addr: '127.0.0.1:4318',
    active_sessions: 0,
    remote_console: 'http://127.0.0.1:4318/remote',
    ...overrides,
  };
}

const TOKEN = 'haru_remote_fixture_token';

describe('remote pairing links', () => {
  it('uses the loopback console URL when LAN access is off', () => {
    expect(remoteConsoleUrl(status())).toBe('http://127.0.0.1:4318/remote');
    expect(remotePairingScope(status())).toBe('loopback');
  });

  it('uses the LAN console URL only when the user enabled LAN access', () => {
    const lan = status({
      lan_enabled: true,
      lan_url: 'http://192.168.1.10:4318',
      lan_console: 'http://192.168.1.10:4318/remote',
    });
    expect(remoteConsoleUrl(lan)).toBe('http://192.168.1.10:4318/remote');
    expect(remotePairingScope(lan)).toBe('lan');
  });

  it('falls back to base_url and strips a trailing slash', () => {
    expect(remoteConsoleUrl(status({ remote_console: undefined, base_url: 'http://127.0.0.1:4318/' })))
      .toBe('http://127.0.0.1:4318/remote');
  });

  it('returns no link while the server is stopped or the token is missing', () => {
    expect(remoteConsoleUrl(status({ running: false }))).toBeNull();
    expect(remotePairingLink(status(), TOKEN)).toBe(`http://127.0.0.1:4318/remote#token=${TOKEN}`);
    expect(remotePairingLink(status({ running: false }), TOKEN)).toBeNull();
    expect(remotePairingLink(status(), '  ')).toBeNull();
  });

  it('keeps the token in the fragment and URL-encodes it', () => {
    const link = remotePairingLink(status(), 'haru remote&token');
    expect(link).toBe('http://127.0.0.1:4318/remote#token=haru+remote%26token');
    expect(link?.includes('?')).toBe(false);
  });
});
