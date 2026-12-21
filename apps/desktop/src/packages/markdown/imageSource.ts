/**
 * Chat image-source policy.
 *
 * Markdown can name many kinds of image. This module is the one place that
 * decides which of them are safe to resolve:
 *
 * - local raster files inside the open checkout are fetched through the
 *   backend's bounded preview command (never the asset protocol);
 * - inline raster data URLs are accepted up to the same byte budget;
 * - blob URLs are kept for live, same-document previews;
 * - remote URLs are not auto-loaded (that would leak the reader's IP) and are
 *   offered as an explicit open action instead;
 * - SVG/HTML and every other scheme are refused.
 *
 * The returned path is a durable Markdown reference. The data URL produced at
 * render time is a cache entry only and is never persisted.
 */

export type ImageSourceKind = 'local' | 'inline' | 'blob' | 'external' | 'unsupported';

export interface ImageSourceInfo {
  kind: ImageSourceKind;
  /** Ready-to-use URL for `inline` / `blob`. */
  src?: string;
  /** Normalized checkout path for `local`. */
  path?: string;
  /** Validated public URL for `external`. */
  externalUrl?: string;
  /** Short note heading for a refused source. */
  title?: string;
  /** Safe reader-facing explanation for a refused source. */
  reason?: string;
}

/** Providers and the backend preview command accept these raster types. */
const RASTER_EXTENSION = /\.(?:png|jpe?g|webp|gif)$/i;
const RASTER_DATA_URL = /^data:image\/(?:png|jpe?g|webp|gif);base64,/i;
/** ~2 MB decoded; the backend caps previews at the same budget. */
export const MAX_INLINE_IMAGE_CHARS = 2_800_000;

const UNSUPPORTED_FORMAT =
  'Only PNG, JPEG, WebP, and GIF images can be shown. SVG and executable formats stay blocked.';
const ATTACH_HINT =
  'Attach the picture with Attach files (the paperclip) in the composer; Aleph copies it into .haru/attachments and can show that project copy.';
const DRIVE_ABSOLUTE = /^[a-zA-Z]:[\\/]/;
const DRIVE_RELATIVE = /^[a-zA-Z]:(?![\\/])/;
const UNC_PATH = /^(?:\\\\|\/\/)[^\\/]/;

function isUncPath(path: string): boolean {
  return UNC_PATH.test(path.trim());
}

function unsupported(title: string, reason: string): ImageSourceInfo {
  return { kind: 'unsupported', title, reason };
}

export function isRasterImagePath(path: string): boolean {
  return RASTER_EXTENSION.test(path);
}

/**
 * Collapse `.`/`..` without touching the filesystem (no Node path in webview).
 * Exported because the image-source tests exercise containment directly.
 */
export function normalizePath(path: string): string {
  const unified = path.replace(/\\/g, '/');
  const drive = unified.match(/^[a-zA-Z]:/)?.[0] ?? '';
  const unc = unified.startsWith('//');
  const rest = drive ? unified.slice(drive.length) : unified;
  const absolute = rest.startsWith('/');
  const out: string[] = [];
  for (const segment of rest.split('/')) {
    if (!segment || segment === '.') continue;
    if (segment === '..') {
      out.pop();
      continue;
    }
    out.push(segment);
  }
  // Preserve the double-separator UNC prefix; the backend must receive a
  // `\\server\share` path rather than a drive-root-relative `/server/share`.
  if (unc) return `\\\\${out.join('\\')}`;
  return `${drive}${absolute ? '/' : ''}${out.join('/')}`;
}

export function isInside(base: string, path: string): boolean {
  // Compare on one separator so a UNC root (`\\server\share`) and a forward-
  // slash candidate share the same prefix shape.
  const root = normalizePath(base).replace(/\\/g, '/').toLowerCase().replace(/\/+$/, '');
  const target = normalizePath(path).replace(/\\/g, '/').toLowerCase();
  return target === root || target.startsWith(`${root}/`);
}

/**
 * The contained filesystem path for an image written by the agent, or null
 * when it is external or would escape the checkout.
 */
export function containedImagePath(src: string, baseDir: string | null): string | null {
  if (isExternalSrc(src) || !baseDir) return null;

  let raw = src;
  if (/^file:/i.test(raw)) {
    try {
      const url = new URL(raw);
      // A `file:` URL with a host is a hosted share, not a local drive path.
      // The classifier converts an explicitly supported UNC workspace into a
      // `//host/share` path before it gets here.
      if (url.hostname && url.hostname.toLowerCase() !== 'localhost') return null;
      raw = decodeURIComponent(url.pathname);
    } catch {
      return null;
    }
    // `/C:/x` -> `C:/x`
    if (/^\/[a-zA-Z]:/.test(raw)) raw = raw.slice(1);
  }

  const absolute = /^([a-zA-Z]:[\\/]|\\\\|\/)/.test(raw);
  const joined = absolute ? raw : `${baseDir.replace(/[\\/]+$/, '')}/${raw.replace(/^\.?[\\/]+/, '')}`;

  return isInside(baseDir, joined) ? normalizePath(joined) : null;
}

function isExternalSrc(src: string): boolean {
  return /^(https?:|data:|blob:|asset:)/i.test(src);
}

/** A conservative reader label for a blocked remote image. */
export function externalImageLabel(raw: string): string {
  try {
    const url = new URL(raw);
    const host = url.hostname.replace(/^www\./i, '');
    const path = url.pathname === '/' ? '' : url.pathname;
    return `${host}${path}`.slice(0, 96);
  } catch {
    return 'Remote image';
  }
}

/** Split a `file:` URL into a local path or an explicitly hosted share. */
function parseFileUrl(raw: string): { path?: string; hosted: boolean } | null {
  if (!/^file:/i.test(raw)) return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== 'file:') return null;
    const host = url.hostname.toLowerCase();
    const decoded = decodeURIComponent(url.pathname);
    if (host && host !== 'localhost') {
      // `file://server/share/x.png` -> `//server/share/x.png`. It is still
      // subject to the workspace containment check below.
      return { path: `//${host}${decoded}`, hosted: true };
    }
    let path = decoded;
    if (/^\/[a-zA-Z]:/.test(path)) path = path.slice(1);
    return { path, hosted: false };
  } catch {
    return { hosted: false };
  }
}

/**
 * Classify a local candidate. The lexical containment check is a cheap filter
 * so a model cannot make the UI ask the backend about arbitrary paths. It is
 * not authorization: `harness_attachment_preview` canonicalizes the resolved
 * path (including symlinks) and re-checks containment and workspace trust
 * before reading a byte.
 */
function classifyLocalPath(path: string, baseDir: string | null): ImageSourceInfo {
  if (!baseDir) {
    return unsupported(
      'Open a project to show this image',
      'Local image paths resolve only inside an open, trusted project.',
    );
  }
  const contained = containedImagePath(path, baseDir);
  if (!contained) {
    return unsupported('Image outside this project', ATTACH_HINT);
  }
  if (!isRasterImagePath(contained)) {
    return unsupported('Image not shown', UNSUPPORTED_FORMAT);
  }
  return { kind: 'local', path: contained };
}

/**
 * Classify a Markdown image source. The caller uses `kind` to decide between
 * the bounded local-preview path, a direct data/blob image, an explicit remote
 * open action, or a blocked note.
 */
export function classifyImageSource(raw: string, baseDir: string | null): ImageSourceInfo {
  const src = raw.trim();
  if (!src) return unsupported('Image not shown', 'The image source is empty.');

  if (/^data:/i.test(src)) {
    if (RASTER_DATA_URL.test(src) && src.length <= MAX_INLINE_IMAGE_CHARS) {
      return { kind: 'inline', src };
    }
    return unsupported('Image not shown', UNSUPPORTED_FORMAT);
  }

  if (/^blob:/i.test(src)) return { kind: 'blob', src };

  if (/^https?:/i.test(src)) {
    return { kind: 'external', externalUrl: src };
  }

  const file = parseFileUrl(src);
  if (file) {
    if (!file.path) return unsupported('Image not shown', 'The file link could not be read.');
    if (file.hosted && (!baseDir || !isUncPath(baseDir))) {
      return unsupported(
        'Network image path blocked',
        `Aleph only reads images inside this workspace. ${ATTACH_HINT}`,
      );
    }
    return classifyLocalPath(file.path, baseDir);
  }

  // `C:foo` is drive-relative and means "the current directory on C:", not
  // `C:\foo`. It is ambiguous in a transcript, so require a full path.
  if (DRIVE_RELATIVE.test(src)) {
    return unsupported(
      'Image path is incomplete',
      'Use a full path such as C:\\work\\project\\image.png, or a path relative to this project.',
    );
  }

  if (UNC_PATH.test(src)) {
    if (!baseDir || !isUncPath(baseDir)) {
      return unsupported(
        'Network image path blocked',
        `Aleph does not read network paths automatically. ${ATTACH_HINT}`,
      );
    }
    return classifyLocalPath(src, baseDir);
  }

  // A drive-letter absolute path is a local path, not a URL scheme. Every
  // other scheme is refused before a filesystem or browser request is made.
  const hasScheme = /^[a-z][a-z0-9+.-]*:/i.test(src) && !DRIVE_ABSOLUTE.test(src);
  if (hasScheme) {
    return unsupported('Image link blocked', 'This image link is not a supported local file.');
  }

  return classifyLocalPath(src, baseDir);
}
