import { useMemo, useState } from 'react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  CaretDownIcon as ChevronDownIcon,
  SidebarSimpleIcon as PanelRightIcon,
} from '@phosphor-icons/react';
import {
  diffStatusLetter,
  normalizeDiffStatus,
  sumDiffStats,
  type DiffStats,
} from '../../markdown/diff';

export interface ChangedFile {
  path: string;
  action: string;
}

/** The canonical diff stat shape; kept as a named alias for this surface. */
export type ChangedFileStats = DiffStats;

function lineTotals(files: ChangedFile[], stats?: Record<string, ChangedFileStats>) {
  if (!stats) return { additions: 0, deletions: 0 };
  return sumDiffStats(
    files.map((file) => stats[file.path]).filter((row): row is ChangedFileStats => Boolean(row)),
  );
}

/**
 * ChangedFiles — the quiet "N files changed" row under an assistant turn.
 *
 * It opens into a scrollable file list and a single review action. Kept as its
 * own component so the turn stays about prose and the review surface owns the
 * file UI. Line counts are optional: when the thread diff is still loading the
 * row falls back to the file count rather than showing a misleading +0 −0.
 */
export default function ChangedFiles({
  files,
  stats,
  onOpenReview,
}: {
  files: ChangedFile[];
  stats?: Record<string, ChangedFileStats>;
  onOpenReview?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const unique = useMemo(() => {
    const seen = new Set<string>();
    return files.filter((file) => {
      if (seen.has(file.path)) return false;
      seen.add(file.path);
      return true;
    });
  }, [files]);

  if (unique.length === 0) return null;

  const totals = lineTotals(unique, stats);
  const hasTotals = Boolean(stats) && (totals.additions > 0 || totals.deletions > 0);
  const preview = unique
    .slice(0, 2)
    .map((file) => file.path.split(/[/\\]/).pop() ?? file.path)
    .join(', ');

  return (
    <div className="haw-files">
      <button
        type="button"
        className="haw-files-card"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        title={open ? 'Hide changed files' : 'Show changed files'}
      >
        <span className="haw-files-card-label">
          {unique.length} file{unique.length === 1 ? '' : 's'} changed
        </span>
        {hasTotals && (
          <span className="haw-files-card-totals">
            <span className="is-add">+{totals.additions}</span>
            <span className="is-del">−{totals.deletions}</span>
          </span>
        )}
        <span className="haw-files-card-preview">
          {preview}
          {unique.length > 2 ? ` +${unique.length - 2} more` : ''}
        </span>
        <span className={`haw-files-card-chevron${open ? ' is-open' : ''}`} aria-hidden>
          <PhosphorIcon icon={ChevronDownIcon} size={16} strokeWidth={1.8} color="currentColor" />
        </span>
      </button>

      {open && (
        <div className="haw-files-list">
          <div className="haw-files-list-head">
            <span>Changed files</span>
            <span>{unique.length}</span>
          </div>
          {unique.map((file) => {
            const row = stats?.[file.path];
            return (
              <div key={file.path} className="haw-files-list-row">
                <span className="haw-files-list-status" data-action={file.action} title={file.action}>
                  {diffStatusLetter(normalizeDiffStatus(file.action))}
                </span>
                <span className="haw-files-list-path">{file.path}</span>
                {row && (
                  <span className="haw-files-list-lines">
                    <span className="is-add">+{row.additions}</span>
                    <span className="is-del">−{row.deletions}</span>
                  </span>
                )}
              </div>
            );
          })}
          {onOpenReview && (
            <button type="button" className="haw-files-review" onClick={onOpenReview}>
              Review changes
              <PhosphorIcon icon={PanelRightIcon} size={16} strokeWidth={1.7} color="currentColor" />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
