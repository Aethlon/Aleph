import * as React from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
  CopyIcon as Copy01Icon,
  CheckIcon as Tick01Icon,
  WarningCircleIcon as AlertCircleIcon,
  EyeIcon as ViewIcon,
} from '@phosphor-icons/react';
import {
  diffChars,
  diffFiles,
  diffPath,
  diffStatusLetter,
  diffWords,
  formatDiffFile,
  splitHunkRows,
  type DiffFile,
  type DiffHunk,
  type DiffLine,
  type InlineDiff as InlineDiffModel,
  type InlineSegment,
  type ParsedDiff,
} from './diff';
import { copyText, COPY_FEEDBACK_MS, type CopyState } from './copy';
import './diff.css';

/**
 * The one diff renderer.
 *
 * Read-only by design. `GitPanel` has stage/unstage/discard wired to
 * `git_apply_patch`; a chat transcript or review pane is a record, so this
 * component never mutates the tree. It renders the canonical model from
 * `./diff` for every surface (chat, Review, Prototype) and exposes optional
 * per-line decorations so the review pane can add comment anchors without
 * forking the row renderer.
 *
 * Large diffs are windowed at three levels - files, hunks and lines - so a
 * 100k-line patch never synchronously mounts 100k rows. All colour comes from
 * `var(--*)` tokens in `diff.css`.
 */

export type DiffInlineMode = 'char' | 'word' | 'off';

export interface DiffLineDecoration {
  className?: string;
  /** Replaces the plain line text (syntax-highlighted nodes). */
  nodes?: React.ReactNode;
  /** Rendered directly after the row (inline review notes). */
  after?: React.ReactNode;
  onClick?: () => void;
  selected?: boolean;
  title?: string;
}

export interface DiffLineContext {
  file: DiffFile;
  hunk: DiffHunk;
  side: 'unified' | 'old' | 'new';
}

export interface InlineDiffProps {
  diff: ParsedDiff;
  /** Shown in the header; falls back to the diff's own path. */
  path?: string;
  /** Start collapsed - used for large diffs inside an already-collapsed row. */
  defaultCollapsed?: boolean;
  /** Max body height; `null` lets the surrounding pane own the scroll. */
  maxHeight?: number | null;
  /** Opens this file's diff in the Git tab. Omitted -> button hidden. */
  onOpenInGit?: (path: string) => void;
  initialMode?: 'unified' | 'split';
  /** Controlled inline-highlight granularity. Uncontrolled when omitted. */
  inlineMode?: DiffInlineMode;
  onInlineModeChange?: (mode: DiffInlineMode) => void;
  /** Wrap long lines (chat) or keep them on one line (review pane). */
  wrapLines?: boolean;
  /** Optional per-line decoration hook for review anchors and highlighting. */
  decorateLine?: (line: DiffLine, ctx: DiffLineContext) => DiffLineDecoration | null;
}

const INLINE_MODE_STORAGE_KEY = 'haru-diff-inline-mode';

/** Hard ceilings that keep one pathological hunk from blocking the frame. */
const HUNK_INITIAL_LINES = 240;
const HUNK_MORE_LINES = 480;
const FILE_INITIAL_HUNKS = 12;
const FILE_MORE_HUNKS = 24;
const BLOCK_INITIAL_FILES = 20;
const MAX_INLINE_PAIRS_PER_HUNK = 160;
/** Above this, char diff has declined and word tokenization is skipped too. */
const WORD_FALLBACK_MAX_CHARS = 2_000;

function readStoredInlineMode(): DiffInlineMode {
  try {
    const value = localStorage.getItem(INLINE_MODE_STORAGE_KEY);
    if (value === 'char' || value === 'word' || value === 'off') return value;
  } catch {
    /* storage can be unavailable in a sandboxed webview */
  }
  return 'char';
}

function useInlineMode(
  controlled: DiffInlineMode | undefined,
  onChange: ((mode: DiffInlineMode) => void) | undefined,
): [DiffInlineMode, (mode: DiffInlineMode) => void] {
  const [local, setLocal] = React.useState<DiffInlineMode>(readStoredInlineMode);
  const mode = controlled ?? local;
  const setMode = React.useCallback(
    (next: DiffInlineMode) => {
      if (controlled === undefined) {
        setLocal(next);
        try {
          localStorage.setItem(INLINE_MODE_STORAGE_KEY, next);
        } catch {
          /* keep the in-memory default */
        }
      }
      onChange?.(next);
    },
    [controlled, onChange],
  );
  return [mode, setMode];
}

/**
 * Inline segments for one changed line pair. Character mode is the primary
 * view; it falls back to word mode when the line pair is too large for a
 * bounded grapheme LCS - except on a minified line, where tokenizing would be
 * the very cost the bound exists to avoid, so highlighting is skipped.
 */
function inlineSegments(before: string, after: string, mode: DiffInlineMode): InlineDiffModel | null {
  if (mode === 'off') return null;
  if (mode === 'char') {
    const chars = diffChars(before, after);
    if (chars) return chars;
    if (before.length > WORD_FALLBACK_MAX_CHARS || after.length > WORD_FALLBACK_MAX_CHARS) return null;
  }
  return diffWords(before, after);
}

function unifiedSegments(lines: DiffLine[], mode: DiffInlineMode): Map<DiffLine, InlineSegment[]> | null {
  if (mode === 'off') return null;
  const map = new Map<DiffLine, InlineSegment[]>();
  let budget = MAX_INLINE_PAIRS_PER_HUNK;
  let i = 0;
  while (i < lines.length) {
    if (lines[i].kind !== 'del') {
      i += 1;
      continue;
    }
    const delStart = i;
    while (i < lines.length && lines[i].kind === 'del') i += 1;
    const addStart = i;
    while (i < lines.length && lines[i].kind === 'add') i += 1;
    const pairs = Math.min(addStart - delStart, i - addStart);
    for (let k = 0; k < pairs && budget > 0; k += 1) {
      budget -= 1;
      const segments = inlineSegments(lines[delStart + k].text, lines[addStart + k].text, mode);
      if (!segments) continue;
      map.set(lines[delStart + k], segments.before);
      map.set(lines[addStart + k], segments.after);
    }
  }
  return map;
}

function splitSegments(rows: ReturnType<typeof splitHunkRows>, mode: DiffInlineMode): Map<DiffLine, InlineSegment[]> | null {
  if (mode === 'off') return null;
  const map = new Map<DiffLine, InlineSegment[]>();
  let budget = MAX_INLINE_PAIRS_PER_HUNK;
  for (const row of rows) {
    if (budget <= 0) break;
    if (!row.left || !row.right || row.left.kind !== 'del' || row.right.kind !== 'add') continue;
    budget -= 1;
    const segments = inlineSegments(row.left.text, row.right.text, mode);
    if (!segments) continue;
    map.set(row.left, segments.before);
    map.set(row.right, segments.after);
  }
  return map;
}

// ── the block ────────────────────────────────────────────────────────────────

export const InlineDiff = React.memo(function InlineDiff({
  diff,
  path,
  defaultCollapsed = false,
  maxHeight = 320,
  onOpenInGit,
  initialMode = 'unified',
  inlineMode: controlledInlineMode,
  onInlineModeChange,
  wrapLines = true,
  decorateLine,
}: InlineDiffProps) {
  const [collapsed, setCollapsed] = React.useState(defaultCollapsed);
  const [mode, setMode] = React.useState<'unified' | 'split'>(initialMode);
  const [inlineMode, setInlineMode] = useInlineMode(controlledInlineMode, onInlineModeChange);
  const [fileLimit, setFileLimit] = React.useState(BLOCK_INITIAL_FILES);

  const files = React.useMemo(() => diffFiles(diff), [diff]);
  const totals = React.useMemo(() => {
    let additions = 0;
    let deletions = 0;
    for (const file of files) {
      additions += file.additions;
      deletions += file.deletions;
    }
    return { additions, deletions };
  }, [files]);

  if (files.length === 0) {
    return (
      <div className="haru-diff haru-diff-empty">
        {path && <span className="haru-diff-empty-path">{path}</span>}
        <span>no changes</span>
      </div>
    );
  }

  const first = files[0];
  const summaryPath = path ?? diffPath(diff) ?? first.path;
  const visibleFiles = files.slice(0, fileLimit);

  if (collapsed) {
    return (
      <div className="haru-diff">
        <button
          type="button"
          className="haru-diff-collapsed"
          aria-expanded={false}
          onClick={() => setCollapsed(false)}
        >
          <Chevron open={false} />
          <span className="haru-diff-path" title={summaryPath}>
            {summaryPath || 'diff'}
          </span>
          <span className="haru-diff-stat">
            <span className="is-add">+{totals.additions}</span>
            <span className="is-del">−{totals.deletions}</span>
          </span>
        </button>
      </div>
    );
  }

  return (
    <div
      className={`haru-diff${wrapLines ? '' : ' is-nowrap'}`}
      role="region"
      aria-label={summaryPath ? `Diff for ${summaryPath}` : 'Diff'}
    >
      <div className={`haru-diff-scroll${maxHeight === null ? ' is-unbounded' : ''}`} style={maxHeight === null ? undefined : { maxHeight }}>
        {visibleFiles.map((file, index) => (
          <FileSection
            key={`${file.path}:${index}`}
            file={file}
            displayPath={index === 0 && path ? path : file.path}
            controls={index === 0}
            mode={mode}
            onModeChange={setMode}
            inlineMode={inlineMode}
            onInlineModeChange={setInlineMode}
            decorateLine={decorateLine}
            onOpenInGit={onOpenInGit}
          />
        ))}
        {files.length > fileLimit && (
          <button
            type="button"
            className="haru-diff-more"
            onClick={() => setFileLimit((value) => value + BLOCK_INITIAL_FILES)}
          >
            Show {Math.min(BLOCK_INITIAL_FILES, files.length - fileLimit)} more files
          </button>
        )}
      </div>
      {diff.truncated && <div className="haru-diff-state">Diff truncated at the size limit.</div>}
    </div>
  );
});

// ── file ─────────────────────────────────────────────────────────────────────

const FileSection = React.memo(function FileSection({
  file,
  displayPath,
  controls,
  mode,
  onModeChange,
  inlineMode,
  onInlineModeChange,
  decorateLine,
  onOpenInGit,
}: {
  file: DiffFile;
  displayPath: string;
  controls: boolean;
  mode: 'unified' | 'split';
  onModeChange: (mode: 'unified' | 'split') => void;
  inlineMode: DiffInlineMode;
  onInlineModeChange: (mode: DiffInlineMode) => void;
  decorateLine?: InlineDiffProps['decorateLine'];
  onOpenInGit?: (path: string) => void;
}) {
  const [open, setOpen] = React.useState(true);
  const [hunkLimit, setHunkLimit] = React.useState(FILE_INITIAL_HUNKS);
  const [copyState, setCopyState] = React.useState<CopyState>('idle');
  const timer = React.useRef<number | null>(null);

  React.useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    [],
  );

  const changedLines = React.useMemo(
    () => file.hunks.some((hunk) => hunk.lines.some((line) => line.kind === 'add' || line.kind === 'del')),
    [file],
  );
  const splittable = changedLines;

  const handleCopy = React.useCallback(() => {
    void copyText(formatDiffFile(file)).then((ok) => {
      setCopyState(ok ? 'copied' : 'failed');
      if (timer.current !== null) window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopyState('idle'), COPY_FEEDBACK_MS);
    });
  }, [file]);

  const visibleHunks = file.hunks.slice(0, hunkLimit);

  return (
    <section className="haru-diff-file" aria-label={displayPath || 'diff'}>
      <div className="haru-diff-file-head">
        <button
          type="button"
          className="haru-diff-file-toggle"
          aria-expanded={open}
          aria-label={`${displayPath || 'diff'} · +${file.additions} −${file.deletions}`}
          onClick={() => setOpen((value) => !value)}
        >
          <Chevron open={open} />
          <span className="haru-diff-path" title={displayPath}>
            {displayPath || 'diff'}
          </span>
          <span className="haru-diff-badge" data-status={file.status} aria-hidden>
            {diffStatusLetter(file.status)}
          </span>
          <span className="haru-diff-stat">
            <span className="is-add">+{file.additions}</span>
            <span className="is-del">−{file.deletions}</span>
          </span>
        </button>
        <div className="haru-diff-actions">
          {open && controls && splittable && (
            <Segmented
              label="Diff layout"
              value={mode}
              options={[
                { value: 'unified', label: 'unified' },
                { value: 'split', label: 'split' },
              ]}
              onChange={(value) => onModeChange(value as 'unified' | 'split')}
            />
          )}
          {open && controls && changedLines && (
            <Segmented
              label="Inline highlighting"
              value={inlineMode}
              options={[
                { value: 'char', label: 'Character' },
                { value: 'word', label: 'Word' },
                { value: 'off', label: 'Off' },
              ]}
              onChange={(value) => onInlineModeChange(value as DiffInlineMode)}
            />
          )}
          <CopyAction onClick={handleCopy} state={copyState} />
          {open && onOpenInGit && displayPath && (
            <button
              type="button"
              className="haru-diff-action"
              onClick={() => onOpenInGit(displayPath)}
              title={`Open the full diff for ${displayPath}`}
              aria-label={`Open the full diff for ${displayPath} in the git tab`}
            >
              <PhosphorIcon icon={ViewIcon} size={10} strokeWidth={1.5} color="currentColor" />
              <span>git</span>
            </button>
          )}
        </div>
      </div>

      {open && (
        <div className="haru-diff-file-body">
          {file.binary ? (
            <div className="haru-diff-state">Binary file — no textual diff.</div>
          ) : file.hunks.length === 0 ? (
            <div className="haru-diff-state">No textual changes.</div>
          ) : (
            visibleHunks.map((hunk, index) => (
              <HunkView
                key={`${index}:${hunk.header}`}
                hunk={hunk}
                file={file}
                mode={mode}
                inlineMode={inlineMode}
                decorateLine={decorateLine}
              />
            ))
          )}
          {file.hunks.length > hunkLimit && (
            <button
              type="button"
              className="haru-diff-more"
              onClick={() => setHunkLimit((value) => value + FILE_MORE_HUNKS)}
            >
              Show {Math.min(FILE_MORE_HUNKS, file.hunks.length - hunkLimit)} more hunks
            </button>
          )}
          {file.truncated && <div className="haru-diff-state">This file was truncated at the size limit.</div>}
        </div>
      )}
    </section>
  );
});

// ── hunk ─────────────────────────────────────────────────────────────────────

const HunkView = React.memo(function HunkView({
  hunk,
  file,
  mode,
  inlineMode,
  decorateLine,
}: {
  hunk: DiffHunk;
  file: DiffFile;
  mode: 'unified' | 'split';
  inlineMode: DiffInlineMode;
  decorateLine?: InlineDiffProps['decorateLine'];
}) {
  const [open, setOpen] = React.useState(true);
  const [extra, setExtra] = React.useState(0);
  const limit = Math.min(hunk.lines.length, HUNK_INITIAL_LINES + extra);
  const shown = React.useMemo(() => hunk.lines.slice(0, limit), [hunk, limit]);
  const counts = React.useMemo(() => {
    let adds = 0;
    let dels = 0;
    for (const line of hunk.lines) {
      if (line.kind === 'add') adds += 1;
      else if (line.kind === 'del') dels += 1;
    }
    return { adds, dels };
  }, [hunk]);

  const rows = React.useMemo(
    () => (mode === 'split' ? splitHunkRows({ ...hunk, lines: shown }, limit) : null),
    [hunk, shown, mode, limit],
  );
  const segments = React.useMemo(
    () => (mode === 'split' ? (rows ? splitSegments(rows, inlineMode) : null) : unifiedSegments(shown, inlineMode)),
    [rows, shown, inlineMode, mode],
  );

  const decorate = React.useCallback(
    (line: DiffLine, side: DiffLineContext['side']) =>
      decorateLine ? decorateLine(line, { file, hunk, side }) : null,
    [decorateLine, file, hunk],
  );

  return (
    <div className="haru-diff-hunk">
      <button
        type="button"
        className="haru-diff-hunk-head"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
      >
        <Chevron open={open} />
        <span className="haru-diff-hunk-header">{hunk.header}</span>
        <span className="haru-diff-hunk-count">
          <span className="is-add">+{counts.adds}</span>
          <span className="is-del">−{counts.dels}</span>
        </span>
      </button>
      {open && (
        <div className="haru-diff-lines">
          {mode === 'split' && rows
            ? rows.map((row, index) => (
                <div className="haru-diff-split-row" key={index}>
                  <SplitCell
                    line={row.left}
                    side="old"
                    segments={row.left ? segments?.get(row.left) : undefined}
                    decoration={row.left ? decorate(row.left, 'old') : null}
                    inlineMode={inlineMode}
                  />
                  <SplitCell
                    line={row.right}
                    side="new"
                    segments={row.right ? segments?.get(row.right) : undefined}
                    decoration={row.right ? decorate(row.right, 'new') : null}
                    inlineMode={inlineMode}
                  />
                </div>
              ))
            : shown.map((line, index) => {
                const decoration = decorate(line, 'unified');
                return (
                  <React.Fragment key={index}>
                    <UnifiedRow
                      line={line}
                      segments={segments?.get(line)}
                      decoration={decoration}
                      inlineMode={inlineMode}
                    />
                    {decoration?.after}
                  </React.Fragment>
                );
              })}
          {limit < hunk.lines.length && (
            <button
              type="button"
              className="haru-diff-more"
              onClick={() => setExtra((value) => value + HUNK_MORE_LINES)}
            >
              Show {Math.min(HUNK_MORE_LINES, hunk.lines.length - limit)} more lines
            </button>
          )}
        </div>
      )}
    </div>
  );
});

// ── rows ────────────────────────────────────────────────────────────────────

function marker(line: DiffLine): string {
  if (line.kind === 'add') return '+';
  if (line.kind === 'del') return '−';
  return ' ';
}

const UnifiedRow = React.memo(function UnifiedRow({
  line,
  segments,
  decoration,
  inlineMode,
}: {
  line: DiffLine;
  segments?: InlineSegment[];
  decoration: DiffLineDecoration | null;
  inlineMode: DiffInlineMode;
}) {
  const interactive = Boolean(decoration?.onClick);
  const activate = () => decoration?.onClick?.();
  return (
    <div
      className={`haru-diff-row is-${line.kind}${interactive ? ' is-clickable' : ''}${
        decoration?.selected ? ' is-selected' : ''
      }${decoration?.className ? ` ${decoration.className}` : ''}`}
      role={interactive ? 'button' : undefined}
      tabIndex={interactive ? 0 : undefined}
      aria-pressed={interactive ? Boolean(decoration?.selected) : undefined}
      title={decoration?.title}
      onClick={interactive ? activate : undefined}
      onKeyDown={
        interactive
          ? (event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                activate();
              }
            }
          : undefined
      }
    >
      <span className="haru-diff-gutter" aria-hidden>
        {line.oldNo ?? ''}
      </span>
      <span className="haru-diff-gutter" aria-hidden>
        {line.newNo ?? ''}
      </span>
      <span className="haru-diff-sign" aria-hidden>
        {marker(line)}
      </span>
      <span className="haru-diff-text">
        {decoration?.nodes ?? <InlineText text={line.text} segments={segments} mode={inlineMode} />}
      </span>
    </div>
  );
});

const SplitCell = React.memo(function SplitCell({
  line,
  side,
  segments,
  decoration,
  inlineMode,
}: {
  line: DiffLine | null;
  side: 'old' | 'new';
  segments?: InlineSegment[];
  decoration: DiffLineDecoration | null;
  inlineMode: DiffInlineMode;
}) {
  if (!line) {
    return <div className="haru-diff-split-cell is-empty" aria-hidden />;
  }
  const interactive = Boolean(decoration?.onClick);
  const activate = () => decoration?.onClick?.();
  return (
    <div
      className={`haru-diff-split-cell is-${line.kind}${interactive ? ' is-clickable' : ''}${
        decoration?.selected ? ' is-selected' : ''
      }${decoration?.className ? ` ${decoration.className}` : ''}`}
      role={interactive ? 'button' : undefined}
      tabIndex={interactive ? 0 : undefined}
      aria-pressed={interactive ? Boolean(decoration?.selected) : undefined}
      title={decoration?.title}
      onClick={interactive ? activate : undefined}
      onKeyDown={
        interactive
          ? (event) => {
              if (event.key === 'Enter' || event.key === ' ') {
                event.preventDefault();
                activate();
              }
            }
          : undefined
      }
    >
      <span className="haru-diff-gutter" aria-hidden>
        {side === 'old' ? line.oldNo ?? '' : line.newNo ?? ''}
      </span>
      <span className="haru-diff-sign" aria-hidden>
        {marker(line)}
      </span>
      <span className="haru-diff-text">
        {decoration?.nodes ?? <InlineText text={line.text} segments={segments} mode={inlineMode} />}
      </span>
    </div>
  );
});

const InlineText = React.memo(function InlineText({
  text,
  segments,
  mode,
}: {
  text: string;
  segments?: InlineSegment[];
  mode: DiffInlineMode;
}) {
  if (!segments || mode === 'off') return <>{text || ' '}</>;
  return (
    <>
      {segments.map((segment, index) =>
        segment.kind === 'same' ? (
          <span key={index}>{segment.text}</span>
        ) : (
          <span key={index} className={`haru-diff-${mode}-${segment.kind}`}>
            {segment.text}
          </span>
        ),
      )}
    </>
  );
});

// ── small chrome ────────────────────────────────────────────────────────────

function Chevron({ open }: { open: boolean }) {
  return (
    <span className={`haru-diff-chevron${open ? ' is-open' : ''}`} aria-hidden>
      <PhosphorIcon icon={ArrowRight01Icon} size={10} strokeWidth={1.5} color="currentColor" />
    </span>
  );
}

function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: Array<{ value: T; label: string }>;
  onChange: (value: T) => void;
}) {
  return (
    <div className="haru-diff-segmented" role="group" aria-label={label}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          aria-pressed={value === option.value}
          onClick={() => onChange(option.value)}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

function CopyAction({ onClick, state }: { onClick: () => void; state: CopyState }) {
  return (
    <button
      type="button"
      className="haru-diff-action"
      onClick={onClick}
      title={state === 'failed' ? 'The clipboard rejected the copy' : 'Copy diff'}
      aria-label="Copy diff"
      data-state={state}
    >
      {state === 'copied' ? (
        <PhosphorIcon icon={Tick01Icon} size={9} strokeWidth={2} color="currentColor" />
      ) : state === 'failed' ? (
        <PhosphorIcon icon={AlertCircleIcon} size={9} strokeWidth={1.8} color="currentColor" />
      ) : (
        <PhosphorIcon icon={Copy01Icon} size={9} strokeWidth={1.5} color="currentColor" />
      )}
      <span>{state === 'copied' ? 'copied' : state === 'failed' ? 'copy failed' : 'copy'}</span>
    </button>
  );
}

/** Canonical name for the read-only chat diff renderer. */
export const DiffBlock = InlineDiff;
