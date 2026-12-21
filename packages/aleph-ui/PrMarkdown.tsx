"use client";

/* eslint-disable @next/next/no-img-element -- shared renderer, no Next dependency */

import * as React from "react";
import ReactMarkdown, {
  type Components,
  type Options as ReactMarkdownOptions,
} from "react-markdown";
import rehypeRaw from "rehype-raw";
import rehypeSanitize, {
  defaultSchema,
  type Options as SanitizeOptions,
} from "rehype-sanitize";
import remarkGfm from "remark-gfm";
import "./PrMarkdown.css";

export type PrMarkdownProps = {
  /** Pull request description markdown / GitHub-flavoured HTML. */
  body: string;
  /** Repository full name, `owner/name`. */
  repo: string;
  /** Git ref (branch, tag or SHA) that relative paths resolve against. */
  refName: string;
  /** Open an external URL in the host instead of navigating the webview. */
  openExternal?: (url: string) => void;
};

const REPO_RE = /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/;
const SCHEME_RE = /^[a-z][a-z0-9+.-]*:/i;
const CONTROL_RE = /[\u0000-\u001f\u007f]/;

const AUTO_IMAGE_HOSTS = new Set(["github.com", "shields.io"]);
const AUTO_IMAGE_SUFFIXES = [
  ".githubusercontent.com",
  ".githubassets.com",
  ".shields.io",
];

function normalizeRepo(repo: string): string | null {
  const value = repo.trim().replace(/^\/+|\/+$/g, "");
  if (!REPO_RE.test(value)) return null;
  const [owner, name] = value.split("/");
  if (!owner || !name || owner === "." || owner === ".." || name === "." || name === "..") {
    return null;
  }
  return `${owner}/${name}`;
}

function encodeRefName(refName: string): string | null {
  const value = refName.trim();
  if (!value || CONTROL_RE.test(value) || value.startsWith("/") || value.endsWith("/")) {
    return null;
  }
  const segments = value.split("/");
  if (segments.some((segment) => !segment || segment === "." || segment === "..")) {
    return null;
  }
  return segments.map((segment) => encodeURIComponent(segment)).join("/");
}

function decodeSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

function normalizeRepoPath(rawPath: string): string | null {
  const unified = rawPath.replace(/\\/g, "/").replace(/^\/+/, "");
  if (!unified) return null;
  const parts: string[] = [];
  for (const segment of unified.split("/")) {
    if (!segment) continue;
    const decoded = decodeSegment(segment);
    if (!decoded || decoded === ".") continue;
    if (decoded === "..") {
      if (parts.length === 0) return null;
      parts.pop();
      continue;
    }
    if (decoded.includes("/") || decoded.includes("\\") || CONTROL_RE.test(decoded)) {
      return null;
    }
    parts.push(encodeURIComponent(decoded));
  }
  if (parts.length === 0) return null;
  return parts.join("/");
}

function splitRefSuffix(raw: string): { path: string; query: string; hash: string } {
  let rest = raw;
  let hash = "";
  let query = "";
  const hashIndex = rest.indexOf("#");
  if (hashIndex >= 0) {
    hash = rest.slice(hashIndex);
    rest = rest.slice(0, hashIndex);
  }
  const queryIndex = rest.indexOf("?");
  if (queryIndex >= 0) {
    query = rest.slice(queryIndex);
    rest = rest.slice(0, queryIndex);
  }
  return { path: rest, query, hash };
}

function isAutoLoadImageUrl(url: URL): boolean {
  if (url.protocol !== "https:") return false;
  if (url.username || url.password) return false;
  if (url.port && url.port !== "443") return false;
  const host = url.hostname.toLowerCase().replace(/\.$/, "");
  if (!host || host.startsWith(".")) return false;
  if (AUTO_IMAGE_HOSTS.has(host)) return true;
  return AUTO_IMAGE_SUFFIXES.some((suffix) => host.endsWith(suffix) && host.length > suffix.length);
}

type LinkTarget = { href: string; external: boolean };

function safeLinkUrl(raw: string): string | null {
  const value = raw.trim();
  if (!value || CONTROL_RE.test(value)) return null;
  try {
    const url = new URL(value);
    if (url.username || url.password) return null;
    const protocol = url.protocol.toLowerCase();
    if (protocol !== "http:" && protocol !== "https:" && protocol !== "mailto:") {
      return null;
    }
    return url.href;
  } catch {
    return null;
  }
}

function resolveLinkTarget(
  raw: string | undefined,
  repo: string | null,
  ref: string | null,
): LinkTarget | null {
  if (typeof raw !== "string") return null;
  const value = raw.trim();
  if (!value || CONTROL_RE.test(value)) return null;
  if (value.startsWith("#")) return { href: value, external: false };
  // Protocol-relative URLs are ambiguous in a desktop webview; refuse them.
  if (value.startsWith("//")) return null;
  if (SCHEME_RE.test(value)) {
    const href = safeLinkUrl(value);
    return href ? { href, external: true } : null;
  }
  if (!repo || !ref) return null;
  const parts = splitRefSuffix(value);
  const path = normalizeRepoPath(parts.path);
  if (!path) return null;
  try {
    const url = new URL(`https://github.com/${repo}/blob/${ref}/${path}${parts.query}${parts.hash}`);
    if (url.protocol !== "https:" || url.hostname !== "github.com") return null;
    return { href: url.href, external: true };
  } catch {
    return null;
  }
}

type ImageTarget =
  | { kind: "auto"; src: string }
  | { kind: "external"; href: string }
  | { kind: "blocked" };

function resolveImageTarget(
  raw: string | undefined,
  repo: string | null,
  ref: string | null,
): ImageTarget {
  if (typeof raw !== "string") return { kind: "blocked" };
  const value = raw.trim();
  if (!value || CONTROL_RE.test(value)) return { kind: "blocked" };
  if (value.startsWith("//")) return { kind: "blocked" };
  if (SCHEME_RE.test(value)) {
    let url: URL;
    try {
      url = new URL(value);
    } catch {
      return { kind: "blocked" };
    }
    if (url.username || url.password) return { kind: "blocked" };
    if (isAutoLoadImageUrl(url)) return { kind: "auto", src: url.href };
    if (url.protocol === "https:" || url.protocol === "http:") {
      return { kind: "external", href: url.href };
    }
    return { kind: "blocked" };
  }
  if (!repo || !ref) return { kind: "blocked" };
  const parts = splitRefSuffix(value);
  const path = normalizeRepoPath(parts.path);
  if (!path) return { kind: "blocked" };
  try {
    const url = new URL(
      `https://raw.githubusercontent.com/${repo}/${ref}/${path}${parts.query}${parts.hash}`,
    );
    if (!isAutoLoadImageUrl(url)) return { kind: "blocked" };
    return { kind: "auto", src: url.href };
  } catch {
    return { kind: "blocked" };
  }
}

function hostLabel(href: string): string {
  try {
    return new URL(href).hostname.replace(/^www\./i, "");
  } catch {
    return "";
  }
}

function safeDimension(value: number | string | undefined): number | undefined {
  const parsed =
    typeof value === "number"
      ? value
      : typeof value === "string" && /^\d+(?:\.\d+)?$/.test(value.trim())
        ? Number(value.trim())
        : NaN;
  if (!Number.isFinite(parsed) || parsed <= 0) return undefined;
  return Math.min(Math.round(parsed), 4096);
}

function handleExternalClick(
  event: React.MouseEvent<HTMLAnchorElement>,
  url: string,
  openExternal?: (url: string) => void,
): void {
  if (!openExternal) return;
  if (event.defaultPrevented || event.button !== 0) return;
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  openExternal(url);
}

function prUrlTransform(url: string): string {
  const value = typeof url === "string" ? url.trim() : "";
  if (!value || CONTROL_RE.test(value)) return "";
  if (value.startsWith("#")) return value;
  if (value.startsWith("//")) return "";
  if (SCHEME_RE.test(value)) {
    const scheme = value.slice(0, value.indexOf(":")).toLowerCase();
    if (scheme === "http" || scheme === "https" || scheme === "mailto") return value;
    return "";
  }
  return value;
}

type PrMarkdownContextValue = {
  repo: string | null;
  refName: string | null;
  openExternal?: (url: string) => void;
};

const PrMarkdownContext = React.createContext<PrMarkdownContextValue>({
  repo: null,
  refName: null,
});
const InsideLinkContext = React.createContext(false);

type PrLinkProps = React.AnchorHTMLAttributes<HTMLAnchorElement> & { node?: unknown };

function PrLink({ href, title, children }: PrLinkProps) {
  const { repo, refName, openExternal } = React.useContext(PrMarkdownContext);
  const target = resolveLinkTarget(href, repo, refName);
  if (!target) {
    return (
      <span
        className="aleph-pr-md-link-blocked"
        title={typeof title === "string" && title ? title : undefined}
      >
        {children}
      </span>
    );
  }
  const isMailto = target.href.toLowerCase().startsWith("mailto:");
  const newTab = target.external && !isMailto;
  return (
    <a
      href={target.href}
      className="aleph-pr-md-link"
      title={typeof title === "string" && title ? title : undefined}
      {...(newTab ? { target: "_blank", rel: "noopener noreferrer" } : {})}
      onClick={
        target.external
          ? (event) => handleExternalClick(event, target.href, openExternal)
          : undefined
      }
    >
      <InsideLinkContext.Provider value={true}>{children}</InsideLinkContext.Provider>
    </a>
  );
}

type PrImageProps = {
  src?: string | Blob;
  alt?: string;
  title?: string;
  width?: number | string;
  height?: number | string;
  node?: unknown;
};

function PrImage({ src, alt, title, width, height }: PrImageProps) {
  const { repo, refName, openExternal } = React.useContext(PrMarkdownContext);
  const insideLink = React.useContext(InsideLinkContext);
  const [failedSrc, setFailedSrc] = React.useState<string | null>(null);
  const target = resolveImageTarget(typeof src === "string" ? src : undefined, repo, refName);
  const altText = typeof alt === "string" ? alt : "";
  const titleText = typeof title === "string" && title.trim() ? title : undefined;

  if (target.kind === "auto" && failedSrc !== target.src) {
    return (
      <img
        className="aleph-pr-md-img"
        src={target.src}
        alt={altText}
        title={titleText}
        width={safeDimension(width)}
        height={safeDimension(height)}
        loading="lazy"
        decoding="async"
        referrerPolicy="no-referrer"
        onError={() => setFailedSrc(target.src)}
      />
    );
  }

  const href =
    target.kind === "auto"
      ? target.src
      : target.kind === "external"
        ? target.href
        : null;
  const label = altText.trim() || (href ? "Open image" : "Image unavailable");
  if (!href) {
    return (
      <span className="aleph-pr-md-img-fallback is-blocked" role="note">
        {label}
      </span>
    );
  }

  const host = hostLabel(href);
  const fallbackTitle = titleText || `Open image${host ? ` on ${host}` : ""}`;
  const body = (
    <>
      <span className="aleph-pr-md-img-fallback-label">{label}</span>
      {host ? <span className="aleph-pr-md-img-fallback-host">{host}</span> : null}
    </>
  );
  if (insideLink) {
    return (
      <span className="aleph-pr-md-img-fallback" title={fallbackTitle}>
        {body}
      </span>
    );
  }
  return (
    <a
      className="aleph-pr-md-img-fallback"
      href={href}
      title={fallbackTitle}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(event) => handleExternalClick(event, href, openExternal)}
    >
      {body}
    </a>
  );
}

type PrInputProps = {
  type?: string;
  checked?: boolean;
  node?: unknown;
};

function PrInput({ type, checked }: PrInputProps) {
  if (type !== "checkbox") return null;
  return (
    <input
      className="aleph-pr-md-checkbox"
      type="checkbox"
      checked={Boolean(checked)}
      disabled
      readOnly
      aria-label={checked ? "Completed task" : "Incomplete task"}
    />
  );
}

const MARKDOWN_COMPONENTS: Components = {
  a: PrLink,
  img: PrImage,
  input: PrInput,
};

const SANITIZE_SCHEMA: SanitizeOptions = {
  attributes: {
    a: ["href", "title"],
    blockquote: ["cite"],
    code: [["className", /^language-./]],
    del: ["cite"],
    details: ["open"],
    img: ["src", "alt", "title", "width", "height"],
    input: [["disabled", true], ["type", "checkbox"], "checked"],
    ins: ["cite"],
    li: [["className", "task-list-item"], "value"],
    ol: [["className", "contains-task-list"], "start"],
    q: ["cite"],
    td: ["align", "colSpan", "rowSpan"],
    th: ["align", "colSpan", "rowSpan", "scope"],
    ul: [["className", "contains-task-list"]],
    "*": ["title", "lang", "dir", "align", "id"],
  },
  clobber: ["ariaDescribedBy", "ariaLabelledBy", "id", "name"],
  clobberPrefix: "user-content-",
  protocols: {
    cite: ["http", "https"],
    href: ["http", "https", "mailto"],
    src: ["http", "https"],
  },
  // Task-list inputs already carry type=checkbox/disabled; clearing the
  // default `required` stops arbitrary raw inputs being coerced into checkboxes.
  required: {},
  strip: [
    "script",
    "style",
    "template",
    "noscript",
    "iframe",
    "object",
    "embed",
    "svg",
    "math",
    "textarea",
    "title",
    "xmp",
    "noembed",
    "noframes",
    "plaintext",
    "base",
    "link",
    "meta",
  ],
  tagNames: (defaultSchema.tagNames ?? []).filter(
    (tag) => tag !== "picture" && tag !== "source",
  ),
};

const REMARK_PLUGINS: NonNullable<ReactMarkdownOptions["remarkPlugins"]> = [remarkGfm];
const REHYPE_PLUGINS: NonNullable<ReactMarkdownOptions["rehypePlugins"]> = [
  rehypeRaw,
  [rehypeSanitize, SANITIZE_SCHEMA],
];

/** Shared pull-request body renderer. GitHub-flavoured markdown + sanitized
 *  raw HTML with safe external links, relative repo links/images, task lists,
 *  tables and an explicit fallback for images that are not auto-loaded. */
export function PrMarkdown({ body, repo, refName, openExternal }: PrMarkdownProps) {
  const contextValue = React.useMemo<PrMarkdownContextValue>(
    () => ({
      repo: normalizeRepo(repo),
      refName: encodeRefName(refName),
      openExternal,
    }),
    [repo, refName, openExternal],
  );
  return (
    <PrMarkdownContext.Provider value={contextValue}>
      <div className="aleph-pr-md" data-pr-markdown="">
        <ReactMarkdown
          remarkPlugins={REMARK_PLUGINS}
          rehypePlugins={REHYPE_PLUGINS}
          urlTransform={prUrlTransform}
          components={MARKDOWN_COMPONENTS}
        >
          {typeof body === "string" ? body : ""}
        </ReactMarkdown>
      </div>
    </PrMarkdownContext.Provider>
  );
}
