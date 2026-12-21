import { type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ArrowUpRightIcon as ArrowUpRight01Icon,
  GlobeIcon,
} from '@phosphor-icons/react';
import {
  Trace,
  TraceCollapsible,
  TraceCollapsibleContent,
  TraceCollapsibleTrigger,
  TraceIcon,
  TraceLine,
  TraceTitle,
} from '../../packages/ui/primitives/trace';

/**
 * Sources — the shadcn AI Elements Sources pattern on top of the Trace
 * component. It says how many links the reply used and opens to the list.
 * Every link is a real anchor in the opened content (never inside the trigger
 * button), so it is keyboard reachable and opens in the default browser.
 */

export interface SourceItem {
  url: string;
  title?: string;
}

const URL_PATTERN = /https?:\/\/[^\s<>"'`)\]]+/gi;
const IGNORED_HOSTS = new Set([
  'localhost',
  '127.0.0.1',
  'tauri.localhost',
  'asset.localhost',
  'ipc.localhost',
]);

function cleanUrl(raw: string): string | null {
  let value = raw.trim();
  while (/[.,;:!?]$/.test(value)) value = value.slice(0, -1);
  try {
    const url = new URL(value);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return null;
    if (IGNORED_HOSTS.has(url.hostname.toLowerCase())) return null;
    return url.toString();
  } catch {
    return null;
  }
}

/** Collect unique web links from tool output / message text. */
export function collectSources(texts: string[], limit = 6): SourceItem[] {  const seen = new Set<string>();
  const out: SourceItem[] = [];
  for (const text of texts) {
    if (!text) continue;
    const matches = text.match(URL_PATTERN) ?? [];
    for (const raw of matches) {
      const url = cleanUrl(raw);
      if (!url || seen.has(url)) continue;
      seen.add(url);
      try {
        out.push({ url, title: new URL(url).hostname.replace(/^www\./i, '') });
      } catch {
        out.push({ url });
      }
      if (out.length >= limit) return out;
    }
  }
  return out;
}

/** Read provider citations projected into a chat turn's `parts.sources`. */
export function parseModelSources(value: unknown): SourceItem[] {
  if (!value || typeof value !== 'object') return [];
  const raw = (value as { sources?: unknown }).sources;
  if (!Array.isArray(raw)) return [];
  const out: SourceItem[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const row = item as Record<string, unknown>;
    const url = typeof row.url === 'string' ? cleanUrl(row.url) : null;
    if (!url || seen.has(url)) continue;
    seen.add(url);
    const title = typeof row.title === 'string' && row.title.trim() ? row.title.trim().slice(0, 200) : undefined;
    out.push({ url, title });
    if (out.length >= 12) break;
  }
  return out;
}

export function Sources({ children, className }: { children: ReactNode; className?: string }) {  return <Trace className={className}>{children}</Trace>;
}

export function SourcesTrigger({
  count,
  label = 'source',
  children,
}: {
  count: number;
  label?: string;
  children?: ReactNode;
}) {
  return (
    <TraceCollapsibleTrigger>
      <TraceLine>
        <TraceIcon>
          <PhosphorIcon icon={GlobeIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </TraceIcon>
        <TraceTitle>
          {children ?? `Used ${count} ${label}${count === 1 ? '' : 's'}`}
        </TraceTitle>
      </TraceLine>
    </TraceCollapsibleTrigger>
  );
}

export function SourcesContent({ children }: { children: ReactNode }) {
  return (
    <TraceCollapsibleContent>
      <Trace>{children}</Trace>
    </TraceCollapsibleContent>
  );
}

export function Source({ href, title }: { href: string; title?: string }) {
  let host = href;
  try {
    host = new URL(href).hostname.replace(/^www\./i, '');
  } catch {
    /* keep the raw href as the label */
  }
  return (
    <a className="haru-source-link" href={href} target="_blank" rel="noreferrer noopener">
      <TraceLine>
        <TraceIcon>
          <PhosphorIcon icon={GlobeIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </TraceIcon>
        <TraceTitle>
          {title || host}
          <span className="haru-sr-only"> (opens in a new tab)</span>
        </TraceTitle>
        <TraceIcon>
          <PhosphorIcon icon={ArrowUpRight01Icon} size={12} strokeWidth={1.7} color="currentColor" />
        </TraceIcon>
      </TraceLine>
    </a>
  );
}

/** The compact row used under an assistant reply. */
export function SourceList({ sources }: { sources: SourceItem[] }) {
  if (sources.length === 0) return null;
  return (
    <Sources className="haru-sources">
      <TraceCollapsible>
        <SourcesTrigger count={sources.length} />
        <SourcesContent>
          {sources.map((source) => (
            <Source key={source.url} href={source.url} title={source.title} />
          ))}
        </SourcesContent>
      </TraceCollapsible>
    </Sources>
  );
}
