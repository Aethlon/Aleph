/**
 * Remote path helpers for the SFTP browser.
 *
 * The backend lists whatever path it is given and returns `entry.path` as the
 * server reported it, so the UI never assumes an absolute root. ".", "/",
 * "./dir" and "/home/me/dir" all round-trip through these helpers.
 */

export function normalizeRemotePath(path: string): string {
  const trimmed = (path ?? '').trim();
  if (!trimmed) return '.';
  if (trimmed === '/') return '/';
  let out = trimmed.replace(/\/+/g, '/');
  if (out.length > 1) out = out.replace(/\/+$/, '');
  return out || '.';
}

/** True when up-navigation has nowhere to go. */
export function isRemoteRoot(path: string): boolean {
  const normalized = normalizeRemotePath(path);
  return normalized === '.' || normalized === '/';
}

/**
 * Parent of `path`, or null at the root. Absolute paths keep their leading
 * slash; the initial "." home path returns "." until it leaves home.
 */
export function parentRemotePath(path: string): string | null {
  const normalized = normalizeRemotePath(path);
  if (isRemoteRoot(normalized)) return null;
  const absolute = normalized.startsWith('/');
  const parts = normalized.split('/').filter((part) => part && part !== '.');
  if (parts.length <= 1) return absolute ? '/' : '.';
  parts.pop();
  return `${absolute ? '/' : ''}${parts.join('/')}`;
}

/** Join one entry name onto a directory path without doubling separators. */
export function joinRemotePath(dir: string, name: string): string {
  const normalized = normalizeRemotePath(dir);
  if (normalized === '/') return `/${name}`;
  if (normalized === '.') return `./${name}`;
  return `${normalized}/${name}`;
}

export interface RemoteBreadcrumb {
  label: string;
  path: string;
}

/**
 * Breadcrumbs for the current directory. The last item is the current page;
 * the first is the home/root anchor. A path with no segments has one item.
 */
export function remoteBreadcrumbs(path: string): RemoteBreadcrumb[] {
  const normalized = normalizeRemotePath(path);
  if (isRemoteRoot(normalized)) {
    return [{ label: normalized === '/' ? 'Root' : 'Home', path: normalized }];
  }
  const absolute = normalized.startsWith('/');
  const parts = normalized.split('/').filter((part) => part && part !== '.');
  const crumbs: RemoteBreadcrumb[] = [
    { label: absolute ? 'Root' : 'Home', path: absolute ? '/' : '.' },
  ];
  let accumulated = '';
  for (const part of parts) {
    accumulated += `/${part}`;
    crumbs.push({
      label: part,
      path: `${absolute ? '' : '.'}${accumulated}`,
    });
  }
  return crumbs;
}

/**
 * A new folder is one segment, never a path. Reject separators and the two
 * traversal names so a typo cannot target somewhere outside the open folder.
 */
export function isSafeEntryName(name: string): boolean {
  const trimmed = name.trim();
  return (
    trimmed.length > 0 &&
    trimmed.length <= 255 &&
    trimmed !== '.' &&
    trimmed !== '..' &&
    !/[\\/]/.test(trimmed) &&
    ![...trimmed].some((char) => char.charCodeAt(0) < 32)
  );
}

export function formatSftpSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 ? value.toFixed(0) : value.toFixed(1)} ${units[unit]}`;
}
