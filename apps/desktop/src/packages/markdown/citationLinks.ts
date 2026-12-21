import type { MdInline } from './markdown-ast';

/** Plain text of an inline subtree, used to recognise citation labels. */
export function inlinePlainText(nodes: MdInline[]): string {
  let out = '';
  for (const node of nodes) {
    switch (node.type) {
      case 'text':
      case 'code':
        out += node.value;
        break;
      case 'strong':
      case 'em':
      case 'del':
        out += inlinePlainText(node.children);
        break;
      case 'link':
        out += inlinePlainText(node.children);
        break;
      case 'image':
        out += node.alt;
        break;
      case 'break':
        out += ' ';
        break;
      default:
        break;
    }
  }
  return out;
}

export interface CitationLink {
  url: string;
  /** The visible citation number, without brackets. */
  index: string;
  /** Optional Markdown link title, treated as the source title. */
  title?: string;
}

const CITATION_LABEL = /^\[?(\d{1,3}(?:\s*[-–]\s*\d{1,3})?)\]?$/;

/**
 * Convert a Markdown link to an inline citation only when both sides are
 * recognisably a source citation: a short numeric label and a public http(s)
 * URL. Ordinary labelled links keep the existing anchor rendering.
 */
export function citationFromLink(
  href: string,
  label: string,
  title?: string,
): CitationLink | null {
  const text = label.trim();
  const index = text.match(CITATION_LABEL)?.[1];
  if (!index) return null;
  const url = safeCitationUrl(href);
  if (!url) return null;
  return { url, index, title: title?.trim() || undefined };
}

/**
 * A public citation URL. Loopback, link-local, private-network and credential
 * URLs are not citations in chat; they fall back to the normal link renderer
 * (and still require an explicit click to open).
 */
export function safeCitationUrl(raw: string): string | null {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return null;
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') return null;
  if (url.username || url.password) return null;
  // A fully qualified name may keep its trailing root dot (`localhost.`); it
  // resolves exactly like the bare name, so normalise before any host check.
  const host = url.hostname.toLowerCase().replace(/\.$/, '');
  if (!host || host === 'localhost' || host.endsWith('.localhost')) return null;
  if (host.endsWith('.local') || host.endsWith('.internal') || host.endsWith('.home.arpa')) return null;
  if (!host.includes('.') && !host.includes(':')) return null;

  if (host.startsWith('[')) {
    const v6 = host.slice(1, -1);
    if (
      v6 === '::1' ||
      v6 === '::' ||
      v6.startsWith('fe80:') ||
      v6.startsWith('fc') ||
      v6.startsWith('fd') ||
      v6.startsWith('::ffff:')
    ) {
      return null;
    }
  } else if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(host)) {
    const [a, b] = host.split('.').map(Number);
    if (a === 10 || a === 127 || a === 0) return null;
    if (a === 169 && b === 254) return null;
    if (a === 172 && b >= 16 && b <= 31) return null;
    if (a === 192 && b === 168) return null;
    if (a === 100 && b >= 64 && b <= 127) return null;
  }
  return url.toString();
}
