import { PhosphorIcon } from '../PhosphorIcon';
import {
  LinkIcon as Link01Icon,
} from '@phosphor-icons/react';
import { openInHaruBrowser } from '../../lib/openInHaruBrowser';
import { HoverCard, HoverCardContent, HoverCardTrigger } from '../../packages/ui/primitives/hover-card';

/**
 * Inline Citation — a source that sits in the line it supports.
 *
 * It is a hover card on a real button, so the trigger is keyboard reachable and
 * the link inside opens in a new tab. Only http(s) URLs render. `label` is the
 * short marker used inside prose (for example a numeric citation); `title` is
 * the source heading shown in the card.
 */
export function InlineCitation({
  url,
  title,
  label,
  compact,
}: {
  url: string;
  title?: string;
  label?: string;
  /** Smaller trigger for a citation inside a paragraph. */
  compact?: boolean;
}) {
  const parsed = parseHttpUrl(url);
  if (!parsed) return null;
  const host = parsed.hostname.replace(/^www\./i, '');
  const visibleLabel =
    label?.trim() || title?.trim() || parsed.pathname.split('/').filter(Boolean).pop() || host;

  return (
    <HoverCard openDelay={10} closeDelay={100}>
      <HoverCardTrigger>
        <button
          type="button"
          className="haru-citation-trigger"
          data-compact={compact || undefined}
          aria-label={`Source: ${host}`}
        >
          <PhosphorIcon icon={Link01Icon} size={compact ? 10 : 11} strokeWidth={1.7} color="currentColor" />
          <span>{visibleLabel.length > 34 ? `${visibleLabel.slice(0, 33)}…` : visibleLabel}</span>
        </button>
      </HoverCardTrigger>
      <HoverCardContent
        className="haru-citation-card"
        style={{
          background: 'var(--bg-panel)',
          border: '1px solid var(--border)',
          borderRadius: 'var(--radius-card)',
          boxShadow: 'var(--dock-shadow)',
          padding: 12,
        }}
      >
        {title && <div className="haru-citation-title">{title}</div>}
        <a
          className="haru-citation-link"
          href={parsed.href}
          target="_blank"
          rel="noreferrer noopener"
          onClick={(event) => {
            if (openInHaruBrowser(parsed.href)) event.preventDefault();
          }}
        >
          {host}
          <span className="haru-sr-only"> (opens in a new tab)</span>
        </a>
        <div className="haru-citation-url">{parsed.href}</div>
      </HoverCardContent>
    </HoverCard>
  );
}

function parseHttpUrl(raw: string): URL | null {
  try {
    const url = new URL(raw);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return null;
    return url;
  } catch {
    return null;
  }
}
