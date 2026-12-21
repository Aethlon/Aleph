import { useMemo } from 'react';
import { FileCodeIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import '../agent-ui-controls.css';

/**
 * ToolDiff — a quiet unified-diff renderer for edit/write tool results.
 *
 * Lines are classified from the text itself (never guessed): added, removed,
 * hunk headers, file metadata and context. Totals are counted from the diff
 * unless the caller already has authoritative numbers. An empty diff says so
 * instead of drawing an empty box.
 */
export interface ToolDiffProps {
  diff: string;
  filePath?: string | null;
  additions?: number | null;
  deletions?: number | null;
  maxHeight?: number;
  emptyLabel?: string;
  className?: string;
}

type DiffKind = 'add' | 'remove' | 'hunk' | 'meta' | 'context';

/**
 * A tool result can carry a whole-file diff. Totals stay counted over the full
 * text, but only this many rows are mounted; the rest is one summary row.
 */
const MAX_RENDERED_LINES = 1_500;

function classify(line: string): DiffKind {
  if (line.startsWith('@@')) return 'hunk';
  if (
    line.startsWith('+++') ||
    line.startsWith('---') ||
    line.startsWith('diff --git') ||
    line.startsWith('index ') ||
    line.startsWith('new file mode') ||
    line.startsWith('deleted file mode') ||
    line.startsWith('\\ No newline')
  ) {
    return 'meta';
  }
  if (line.startsWith('+')) return 'add';
  if (line.startsWith('-')) return 'remove';
  return 'context';
}

function sign(kind: DiffKind): string {
  if (kind === 'add') return '+';
  if (kind === 'remove') return '−';
  if (kind === 'hunk') return '@';
  return ' ';
}

export default function ToolDiff({
  diff,
  filePath,
  additions,
  deletions,
  maxHeight = 300,
  emptyLabel = 'No changes in this diff.',
  className,
}: ToolDiffProps) {
  const lines = useMemo(() => (diff ? diff.replace(/\r\n/g, '\n').split('\n') : []), [diff]);
  const counted = useMemo(() => {
    let add = 0;
    let del = 0;
    for (const line of lines) {
      if (line.startsWith('+++') || line.startsWith('---')) continue;
      if (line.startsWith('+')) add += 1;
      else if (line.startsWith('-')) del += 1;
    }
    return { add, del };
  }, [lines]);

  const shownAdd = additions ?? counted.add;
  const shownDel = deletions ?? counted.del;
  const empty = diff.trim().length === 0;
  const rendered = lines.length > MAX_RENDERED_LINES ? lines.slice(0, MAX_RENDERED_LINES) : lines;
  const hidden = lines.length - rendered.length;

  return (
    <div className={`haru-au${className ? ` ${className}` : ''}`}>
      <div className="haru-au-inline" style={{ padding: '2px 2px 4px' }}>
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
          <PhosphorIcon icon={FileCodeIcon} size={12} strokeWidth={1.7} color="currentColor" />
        </span>
        <span className="haru-au-truncate haru-au-mono" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
          {filePath || 'changes'}
        </span>
        <span className="haru-au-spacer" />
        {!empty ? (
          <span className="haru-au-diff-totals" aria-label={`${shownAdd} additions, ${shownDel} deletions`}>
            <span className="is-add">+{shownAdd}</span>
            <span className="is-del">−{shownDel}</span>
          </span>
        ) : null}
      </div>

      {empty ? (
        <div className="haru-au-note">
          <span className="haru-au-note-body">{emptyLabel}</span>
        </div>
      ) : (
        <pre
          className="haru-au-diff haru-au-scroll"
          style={{ maxHeight }}
          tabIndex={0}
          role="group"
          aria-label={`Diff${filePath ? ` for ${filePath}` : ''}: ${shownAdd} additions, ${shownDel} deletions`}
        >
          {rendered.map((line, index) => {
            const kind = classify(line);
            return (
              <span key={index} className="haru-au-diff-line" data-kind={kind}>
                <span className="haru-au-diff-sign" aria-hidden="true">
                  {sign(kind)}
                </span>
                <span>{line.length > 0 ? line : ' '}</span>
              </span>
            );
          })}
          {hidden > 0 && (
            <span className="haru-au-diff-line" data-kind="meta">
              <span className="haru-au-diff-sign" aria-hidden="true">
                …
              </span>
              <span>{hidden} more line{hidden === 1 ? '' : 's'} not shown</span>
            </span>
          )}
        </pre>
      )}
    </div>
  );
}
