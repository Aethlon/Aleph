import type { HostProfile } from './types';

export interface ParsedPairing {
  baseUrl: string;
  token: string;
  label?: string;
}

export function normalizeServerBase(raw: string): string {
  let value = raw.trim().replace(/\/+$/, '');
  if (!value) return '';
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) {
    value = `http://${value}`;
  }
  try {
    const parsed = new URL(value);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return '';
    if (!parsed.hostname) return '';
    let pathname = parsed.pathname.replace(/\/+$/, '');
    if (pathname === '/remote' || pathname.endsWith('/remote')) {
      pathname = pathname.slice(0, -'/remote'.length);
    }
    return `${parsed.origin}${pathname}`.replace(/\/+$/, '');
  } catch {
    return '';
  }
}

export function inferScope(baseUrl: string): HostProfile['scope'] {
  try {
    const host = new URL(baseUrl).hostname.toLowerCase();
    if (host === '127.0.0.1' || host === 'localhost' || host === '::1') return 'loopback';
    if (
      host.startsWith('192.168.') ||
      host.startsWith('10.') ||
      /^172\.(1[6-9]|2\d|3[01])\./.test(host) ||
      host.endsWith('.local')
    ) {
      return 'lan';
    }
    return 'tunnel';
  } catch {
    return 'tunnel';
  }
}

export function inferHostLabel(baseUrl: string): string {
  try {
    const u = new URL(baseUrl);
    if (u.hostname === '127.0.0.1' || u.hostname === 'localhost') return 'Local Machine';
    return u.hostname;
  } catch {
    return 'Aleph Desktop';
  }
}

/**
 * Parse a pairing QR payload, desktop pairing link (`http://host:4318/remote#token=...`),
 * deep link (`haru-remote://pair?url=...&token=...`), or JSON object.
 */
export function parsePairingInput(rawInput: string): ParsedPairing | null {
  const input = rawInput.trim();
  if (!input) return null;

  if (input.startsWith('{')) {
    try {
      const obj = JSON.parse(input) as { url?: string; baseUrl?: string; token?: string; label?: string };
      const url = normalizeServerBase(obj.baseUrl || obj.url || '');
      const token = (obj.token || '').trim();
      if (url && token) return { baseUrl: url, token, label: obj.label?.trim() || undefined };
    } catch {
      return null;
    }
  }

  try {
    const parsed = new URL(input);
    if (parsed.protocol === 'haru-remote:') {
      const targetUrl = normalizeServerBase(parsed.searchParams.get('url') || '');
      const token = (parsed.searchParams.get('token') || '').trim();
      const label = parsed.searchParams.get('label')?.trim() || undefined;
      if (targetUrl && token) return { baseUrl: targetUrl, token, label };
    }

    const hashParams = new URLSearchParams(parsed.hash.replace(/^#/, ''));
    const hashToken = (hashParams.get('token') || parsed.searchParams.get('token') || '').trim();
    const baseUrl = normalizeServerBase(`${parsed.origin}${parsed.pathname}`);
    if (baseUrl && hashToken) {
      return {
        baseUrl,
        token: hashToken,
        label: hashParams.get('label')?.trim() || parsed.searchParams.get('label')?.trim() || undefined,
      };
    }
  } catch {
    return null;
  }

  return null;
}
