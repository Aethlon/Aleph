import type { DaemonStatus } from '../api/system';

/** Where the console URL reaches the machine from. */
export type RemotePairingScope = 'lan' | 'loopback';

/**
 * The console URL for a pairing.
 *
 * `lan_console` is used only when the user deliberately started the server
 * with local-network access. Otherwise the loopback URL is the only target;
 * reaching it from another device is the user's own tunnel, never automatic
 * exposure.
 */
export function remoteConsoleUrl(status: DaemonStatus | null | undefined): string | null {
  if (!status?.running) return null;
  if (status.lan_enabled && status.lan_console) return status.lan_console;
  if (status.remote_console) return status.remote_console;
  if (status.base_url) return `${status.base_url.replace(/\/+$/, '')}/remote`;
  return null;
}

/**
 * Build the link that both the copy action and the QR code use. The token is
 * carried in the URL fragment: it is consumed by the console once, never sent
 * to the server, and never stored by this module.
 */
export function remotePairingLink(
  status: DaemonStatus | null | undefined,
  token: string | null | undefined,
): string | null {
  const url = remoteConsoleUrl(status);
  const value = token?.trim();
  if (!url || !value) return null;
  return `${url}#${new URLSearchParams({ token: value }).toString()}`;
}

/** The scope of the link, for honest QR/link copy. */
export function remotePairingScope(status: DaemonStatus | null | undefined): RemotePairingScope {
  return status?.running && status.lan_enabled && status.lan_console ? 'lan' : 'loopback';
}
