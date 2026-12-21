declare const process: {
  env: {
    EXPO_PUBLIC_ALEPH_DASHBOARD_URL?: string;
    EXPO_PUBLIC_SUPABASE_URL?: string;
    EXPO_PUBLIC_SUPABASE_PUBLISHABLE_KEY?: string;
  };
};

export const DEFAULT_ALEPH_DASHBOARD_URL = 'https://aleph.aethlon.xyz';
export const DEFAULT_SUPABASE_URL = 'https://hspxioksdzphytkortfo.supabase.co';
export const DEFAULT_SUPABASE_PUBLISHABLE_KEY =
  'sb_publishable_herFKqN_iqDK6cB9BOo9-Q_ZhhCUg9Z';

function normalizeOrigin(raw: string | undefined): string {
  const value = (raw || '').trim();
  if (!value) return '';
  try {
    const parsed = new URL(value);
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return '';
    if (!parsed.hostname) return '';
    return parsed.origin;
  } catch {
    return '';
  }
}

export const ALEPH_DASHBOARD_URL =
  normalizeOrigin(process.env.EXPO_PUBLIC_ALEPH_DASHBOARD_URL) ||
  DEFAULT_ALEPH_DASHBOARD_URL;

export const SUPABASE_URL =
  normalizeOrigin(process.env.EXPO_PUBLIC_SUPABASE_URL) || DEFAULT_SUPABASE_URL;

export const SUPABASE_PUBLISHABLE_KEY =
  (process.env.EXPO_PUBLIC_SUPABASE_PUBLISHABLE_KEY || '').trim() ||
  DEFAULT_SUPABASE_PUBLISHABLE_KEY;

export const ALEPH_LINK_CODE_MIN_LENGTH = 4;
export const ALEPH_LINK_CODE_MAX_LENGTH = 16;

export function normalizeLinkCode(raw: string): string {
  return (raw || '').replace(/[^A-Za-z0-9]/g, '').toUpperCase();
}

export function formatLinkCode(raw: string): string {
  const normalized = normalizeLinkCode(raw);
  if (normalized.length === 8) {
    return `${normalized.slice(0, 4)}-${normalized.slice(4)}`;
  }
  return normalized;
}

export function formatLinkCodeInput(raw: string): string {
  const normalized = normalizeLinkCode(raw).slice(0, ALEPH_LINK_CODE_MAX_LENGTH);
  if (normalized.length > 4) {
    return `${normalized.slice(0, 4)}-${normalized.slice(4)}`;
  }
  return normalized;
}

export function isValidLinkCode(raw: string): boolean {
  const value = (raw || '').trim();
  if (!value || !/^[A-Za-z0-9-]+$/.test(value)) return false;
  const normalized = normalizeLinkCode(value);
  return (
    normalized.length >= ALEPH_LINK_CODE_MIN_LENGTH &&
    normalized.length <= ALEPH_LINK_CODE_MAX_LENGTH
  );
}

export function buildDashboardLinkUrl(code: string): string {
  return `${ALEPH_DASHBOARD_URL}/link?code=${encodeURIComponent(formatLinkCode(code))}`;
}

export interface ParsedAlephLink {
  code: string;
  /** Canonical dashboard link on the configured Aleph dashboard origin. */
  url: string;
}

function parseUrl(raw: string): URL | null {
  try {
    return new URL(raw.trim());
  } catch {
    return null;
  }
}

function singleCodeParam(url: URL): string | null {
  const keys = Array.from(url.searchParams.keys());
  if (keys.length !== 1 || keys[0] !== 'code') return null;
  const rawCode = url.searchParams.get('code') || '';
  if (!isValidLinkCode(rawCode)) return null;
  return normalizeLinkCode(rawCode);
}

/**
 * Strictly validates a QR payload as `{DASHBOARD_URL}/link?code=<CODE>` on the
 * configured Aleph dashboard origin. Rejects every other host, path, scheme,
 * extra query parameter, hash, or non-code payload.
 */
export function parseDashboardLinkQr(raw: string): ParsedAlephLink | null {
  const input = (raw || '').trim();
  if (!input) return null;
  const parsed = parseUrl(input);
  if (!parsed) return null;
  if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') return null;
  if (parsed.username || parsed.password) return null;
  if (parsed.pathname !== '/link') return null;
  if (parsed.hash) return null;

  let configured: URL;
  try {
    configured = new URL(ALEPH_DASHBOARD_URL);
  } catch {
    return null;
  }
  if (parsed.origin !== configured.origin) return null;
  if (configured.pathname && configured.pathname !== '/') {
    // A path-prefixed dashboard override is not a supported link origin.
    return null;
  }

  const code = singleCodeParam(parsed);
  if (!code) return null;
  return { code, url: buildDashboardLinkUrl(code) };
}

/**
 * Translates `aleph://link?code=XXXX-XXXX` into the canonical dashboard link.
 * Never accepts an arbitrary URL or any parameter other than `code`.
 */
export function parseAlephDeepLink(raw: string): ParsedAlephLink | null {
  const input = (raw || '').trim();
  if (!input) return null;
  // Strict shape: aleph://link?code=<CODE>. No other host, path, hash, or
  // parameter is accepted, and the query is parsed without trusting any URL
  // supplied inside the deep link.
  const match = input.match(/^aleph:\/\/link\/?(?:\?([^#]*))?$/i);
  if (!match) return null;
  const params = new URLSearchParams(match[1] || '');
  const keys = Array.from(params.keys());
  if (keys.length !== 1 || keys[0] !== 'code') return null;
  const rawCode = params.get('code') || '';
  if (!isValidLinkCode(rawCode)) return null;
  const code = normalizeLinkCode(rawCode);
  return { code, url: buildDashboardLinkUrl(code) };
}

/** Manual-entry parser: accepts a bare code, a dashboard link, or an aleph deep link. */
export function parseLinkCodeInput(raw: string): ParsedAlephLink | null {
  const input = (raw || '').trim();
  if (!input) return null;
  if (/^aleph:/i.test(input)) return parseAlephDeepLink(input);
  if (/^https?:\/\//i.test(input)) return parseDashboardLinkQr(input);
  const bare = input.replace(/\s+/g, '');
  if (!isValidLinkCode(bare)) return null;
  const code = normalizeLinkCode(bare);
  return { code, url: buildDashboardLinkUrl(code) };
}
