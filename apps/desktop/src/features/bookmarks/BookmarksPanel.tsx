// Bookmarks view. The store is shared with the editor gutter, so this panel
// and Ctrl+Alt+K can never disagree about what is bookmarked.
import { useMemo } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  BookmarkSimpleIcon as Bookmark01Icon,
  TrashIcon as Delete02Icon,
  ArrowRightIcon as ArrowRight01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { useBookmarkStore } from '../../store/bookmarkStore';
import './bookmarks.css';

function relPath(path: string, root: string): string {
  const p = path.replace(/\\/g, '/');
  const r = root.replace(/\\/g, '/').replace(/\/+$/, '');
  return r && p.toLowerCase().startsWith(`${r.toLowerCase()}/`) ? p.slice(r.length + 1) : p;
}

function baseName(path: string): string {
  return path.split('/').pop() || path;
}

export default function BookmarksPanel() {
  const bookmarks = useBookmarkStore((s) => s.bookmarks);
  const remove = useBookmarkStore((s) => s.remove);
  const clearPath = useBookmarkStore((s) => s.clearPath);
  const clearAll = useBookmarkStore((s) => s.clearAll);
  const projectRoot = useHaruStore((s) => s.currentProject?.path);
  const currentDir = useStore((s) => s.currentDir);
  const root = projectRoot ?? currentDir ?? '';

  const groups = useMemo(
    () => Object.entries(bookmarks)
      .filter(([, lines]) => lines.length > 0)
      .filter(([path]) => {
        if (!root) return true;
        const p = path.replace(/\\/g, '/').toLowerCase();
        const r = root.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
        return p === r || p.startsWith(`${r}/`);
      })
      .sort(([a], [b]) => a.localeCompare(b)),
    [bookmarks, root],
  );
  const total = groups.reduce((sum, [, lines]) => sum + lines.length, 0);
  const clearVisible = () => {
    if (!root) {
      clearAll();
      return;
    }
    for (const [path] of groups) clearPath(path);
  };

  const jump = (path: string, line: number) => {
    void (async () => {
      try { await useStore.getState().openFile(path); } catch { /* already open */ }
      window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path, line, column: 1 } }));
    })();
  };

  return (
    <div className="haru-bookmarks">
      <header className="haru-bookmarks-header">
        <span className="haru-bookmarks-title">
          <PhosphorIcon icon={Bookmark01Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
          Bookmarks
        </span>
        <span className="haru-bookmarks-meta">
          {total} mark{total === 1 ? '' : 's'} · {groups.length} file{groups.length === 1 ? '' : 's'}
        </span>
        <span className="haru-bookmarks-spacer" />
        {total > 0 && (
          <button className="haru-bookmarks-clear" onClick={clearVisible} title="Clear bookmarks in this project">
            <PhosphorIcon icon={Delete02Icon} size={13} strokeWidth={1.6} />
            Clear project
          </button>
        )}
      </header>

      <div className="haru-bookmarks-body">
        {groups.length === 0 && (
          <div className="haru-bookmarks-empty">
            <PhosphorIcon icon={Bookmark01Icon} size={24} strokeWidth={1.3} color="var(--text-dim)" />
            <span>No bookmarks yet.</span>
            <span className="haru-bookmarks-hint">Press Ctrl+Alt+K in the editor, or run “Toggle Bookmark”.</span>
          </div>
        )}
        {groups.map(([path, lines]) => (
          <section key={path} className="haru-bookmarks-file">
            <div className="haru-bookmarks-file-head" title={path}>
              <span className="haru-bookmarks-file-name">{relPath(path, root)}</span>
              <span className="haru-bookmarks-file-count">{lines.length}</span>
            </div>
            {lines.map((line) => (
              <div key={`${path}:${line}`} className="haru-bookmarks-row">
                <button className="haru-bookmarks-jump" onClick={() => jump(path, line)} title={`Open ${baseName(path)}:${line}`}>
                  <span className="haru-bookmarks-line">L{line}</span>
                  <span className="haru-bookmarks-name">{baseName(path)}</span>
                  <PhosphorIcon icon={ArrowRight01Icon} size={12} strokeWidth={1.5} color="var(--text-dim)" />
                </button>
                <button className="haru-bookmarks-remove" onClick={() => remove(path, line)} title="Remove bookmark">
                  <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.6} />
                </button>
              </div>
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}
