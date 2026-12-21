"use client";

import * as React from "react";
import type { CitationSource } from "./types";

function parseHttpUrl(raw: string): URL | null {
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    return url;
  } catch {
    return null;
  }
}

export function safeCitationUrl(raw: string): string | null {
  const url = parseHttpUrl(raw.trim());
  if (!url) return null;
  if (url.username || url.password) return null;
  const host = url.hostname.toLowerCase().replace(/\.$/, "");
  if (!host || host === "localhost" || host.endsWith(".localhost")) return null;
  if (host.endsWith(".local") || host.endsWith(".internal")) return null;
  if (!host.includes(".") && !host.includes(":")) return null;
  if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(host)) {
    const [a, b] = host.split(".").map(Number);
    if (a === 10 || a === 127 || a === 0) return null;
    if (a === 169 && b === 254) return null;
    if (a === 172 && b >= 16 && b <= 31) return null;
    if (a === 192 && b === 168) return null;
    if (a === 100 && b >= 64 && b <= 127) return null;
  }
  return url.toString();
}

/** Minimal inline citation pill. A page/source sits in the line it supports:
 *  a tiny `[1]` marker that reveals host/title on hover or focus. */
export function InlineCitation({
  url,
  title,
  label,
  compact = true,
}: {
  url: string;
  title?: string;
  label?: string;
  compact?: boolean;
}) {
  const parsed = parseHttpUrl(url);
  if (!parsed) return null;
  const host = parsed.hostname.replace(/^www\./i, "");
  const visible = label?.trim() || title?.trim() || host;
  return (
    <span className="aleph-cite" data-compact={compact || undefined}>
      <a
        href={parsed.href}
        target="_blank"
        rel="noreferrer noopener"
        className="aleph-cite-trigger"
        aria-label={`Source: ${host}`}
      >
        <span aria-hidden="true" className="aleph-cite-dot" />
        <span>{visible.length > 28 ? `${visible.slice(0, 27)}…` : visible}</span>
      </a>
      <span className="aleph-cite-card" role="tooltip">
        {title && <span className="aleph-cite-title">{title}</span>}
        <span className="aleph-cite-host">{host}</span>
        <span className="aleph-cite-url">{parsed.href}</span>
      </span>
    </span>
  );
}

const CITATION_LINK = /^\[?(\d{1,3}(?:\s*[-–—]\s*\d{1,3})?)\]?$/;

export function citationFromLink(
  href: string,
  label: string,
  title?: string,
): { url: string; index: string; title?: string } | null {
  const index = label.trim().match(CITATION_LINK)?.[1];
  if (!index) return null;
  const url = safeCitationUrl(href);
  if (!url) return null;
  return { url, index, title: title?.trim() || undefined };
}

export function SourcesList({ sources }: { sources: CitationSource[] }) {
  if (sources.length === 0) return null;
  return (
    <details className="aleph-sources">
      <summary>
        <span className="aleph-sources-dot" aria-hidden="true" />
        Used {sources.length} source{sources.length === 1 ? "" : "s"}
      </summary>
      <ol>
        {sources.map((source, index) => (
          <li key={source.url}>
            <span className="aleph-sources-index">{index + 1}</span>
            <a href={source.url} target="_blank" rel="noreferrer noopener">
              {source.title || new URL(source.url).hostname.replace(/^www\./i, "")}
            </a>
          </li>
        ))}
      </ol>
    </details>
  );
}

function renderInlineText(text: string, sources: CitationSource[], keyPrefix: string): React.ReactNode[] {
  if (sources.length === 0 || !/\[|【/.test(text)) return [text];
  const out: React.ReactNode[] = [];
  const pattern = /\[(\d{1,3})\]|【(\d{1,3})】/g;
  let last = 0;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    const index = Number(match[1] ?? match[2]);
    const source = sources[index - 1];
    if (!source) continue;
    if (match.index > last) out.push(text.slice(last, match.index));
    out.push(
      <InlineCitation
        key={`${keyPrefix}-cite-${match.index}-${index}`}
        url={source.url}
        title={source.title}
        label={String(index)}
      />,
    );
    last = match.index + match[0].length;
  }
  if (out.length === 0) return [text];
  if (last < text.length) out.push(text.slice(last));
  return out;
}

const INLINE_PATTERN =
  /(\[([^\]]+)\]\(([^)\s]+)(?:\s+"([^"]*)")?\))|(`[^`]+`)|(\*\*[^*]+\*\*)|(\*[^*]+\*)/g;

function renderInline(text: string, sources: CitationSource[], keyPrefix: string): React.ReactNode[] {
  const out: React.ReactNode[] = [];
  let last = 0;
  let match: RegExpExecArray | null;
  INLINE_PATTERN.lastIndex = 0;
  let index = 0;
  while ((match = INLINE_PATTERN.exec(text)) !== null) {
    if (match.index > last) {
      out.push(...renderInlineText(text.slice(last, match.index), sources, `${keyPrefix}-t${index}`));
    }
    const key = `${keyPrefix}-i${index++}`;
    if (match[1]) {
      const label = match[2];
      const href = match[3];
      const title = match[4];
      const citation = citationFromLink(href, label, title);
      if (citation) {
        out.push(
          <InlineCitation
            key={key}
            url={citation.url}
            title={citation.title}
            label={citation.index}
          />,
        );
      } else {
        out.push(
          <a key={key} href={href} target="_blank" rel="noreferrer noopener" className="aleph-md-link">
            {label}
          </a>,
        );
      }
    } else if (match[5]) {
      out.push(
        <code key={key} className="aleph-md-code-inline">
          {match[5].slice(1, -1)}
        </code>,
      );
    } else if (match[6]) {
      out.push(<strong key={key}>{match[6].slice(2, -2)}</strong>);
    } else if (match[7]) {
      out.push(<em key={key}>{match[7].slice(1, -1)}</em>);
    }
    last = match.index + match[0].length;
  }
  if (last < text.length) {
    out.push(...renderInlineText(text.slice(last), sources, `${keyPrefix}-tail`));
  }
  return out;
}

/** Minimal shared Markdown renderer for Aleph surfaces. Supports headings,
 *  lists, blockquotes, fenced code, bold/italic/inline code, links and inline
 *  citations (`[1](url)`, `[1]` or `【1】` with a sources list). */
export function Markdown({
  children,
  sources = [],
  className,
}: {
  children: string;
  sources?: CitationSource[];
  className?: string;
}) {
  const text = children ?? "";
  const blocks: React.ReactNode[] = [];
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  let i = 0;
  let key = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i += 1;
      continue;
    }
    const fence = line.match(/^```(\w+)?\s*$/);
    if (fence) {
      const code: string[] = [];
      i += 1;
      while (i < lines.length && !/^```\s*$/.test(lines[i])) {
        code.push(lines[i]);
        i += 1;
      }
      i += 1;
      blocks.push(
        <pre key={`b${key++}`} className="aleph-md-pre" data-lang={fence[1] || undefined}>
          <code>{code.join("\n")}</code>
        </pre>,
      );
      continue;
    }
    const heading = line.match(/^(#{1,6})\s+(.*)$/);
    if (heading) {
      const level = Math.min(heading[1].length + 1, 6);
      const Tag = `h${level}` as "h2" | "h3" | "h4" | "h5" | "h6";
      blocks.push(
        <Tag key={`b${key++}`} className={`aleph-md-h aleph-md-h${level}`}>
          {renderInline(heading[2], sources, `h${key}`)}
        </Tag>,
      );
      i += 1;
      continue;
    }
    if (/^\s*[-*+]\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*[-*+]\s+/, ""));
        i += 1;
      }
      blocks.push(
        <ul key={`b${key++}`} className="aleph-md-list">
          {items.map((item, n) => (
            <li key={n}>{renderInline(item, sources, `ul${key}-${n}`)}</li>
          ))}
        </ul>,
      );
      continue;
    }
    if (/^\s*\d+\.\s+/.test(line)) {
      const items: string[] = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*\d+\.\s+/, ""));
        i += 1;
      }
      blocks.push(
        <ol key={`b${key++}`} className="aleph-md-list aleph-md-ol">
          {items.map((item, n) => (
            <li key={n}>{renderInline(item, sources, `ol${key}-${n}`)}</li>
          ))}
        </ol>,
      );
      continue;
    }
    if (/^\s*>\s?/.test(line)) {
      const quote: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
        quote.push(lines[i].replace(/^\s*>\s?/, ""));
        i += 1;
      }
      blocks.push(
        <blockquote key={`b${key++}`} className="aleph-md-quote">
          {renderInline(quote.join(" "), sources, `q${key}`)}
        </blockquote>,
      );
      continue;
    }
    const para: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^```/.test(lines[i]) &&
      !/^#{1,6}\s+/.test(lines[i]) &&
      !/^\s*[-*+]\s+/.test(lines[i]) &&
      !/^\s*\d+\.\s+/.test(lines[i]) &&
      !/^\s*>\s?/.test(lines[i])
    ) {
      para.push(lines[i]);
      i += 1;
    }
    blocks.push(
      <p key={`b${key++}`} className="aleph-md-p">
        {renderInline(para.join("\n"), sources, `p${key}`)}
      </p>,
    );
  }
  return <div className={className ? `aleph-md ${className}` : "aleph-md"}>{blocks}</div>;
}
