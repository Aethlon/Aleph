import { PrMarkdown } from '@aleph/ui/PrMarkdown';
import { useCallback, useId, useRef, useState } from 'react';
import type { KeyboardEvent } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  ChatCircleIcon as Comment01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
} from '@phosphor-icons/react';
import { openExternalUrl } from '../../lib/api/system';
import {
  scmCommentPullRequest,
  scmReviewPullRequest,
  type ScmPrChangedFile,
} from '../../lib/api/scm';
import './review-composer.css';

export type ReviewComposerMode = 'discussion' | 'review_comment' | 'approve' | 'request_changes';
type ComposerView = 'write' | 'preview';

interface ComposerDraft {
  mode: ReviewComposerMode;
  body: string;
  view: ComposerView;
  inlinePath: string | null;
  inlineLine: string;
}

const EMPTY_DRAFT: ComposerDraft = {
  mode: 'discussion',
  body: '',
  view: 'write',
  inlinePath: null,
  inlineLine: '',
};

const MODE_OPTIONS: Array<{
  value: ReviewComposerMode;
  label: string;
  submitLabel: string;
  placeholder: string;
}> = [
  {
    value: 'discussion',
    label: 'Discussion comment',
    submitLabel: 'Post comment',
    placeholder: 'Leave a comment…',
  },
  {
    value: 'review_comment',
    label: 'Review comment',
    submitLabel: 'Submit review',
    placeholder: 'Write a review summary (required)…',
  },
  {
    value: 'approve',
    label: 'Approve',
    submitLabel: 'Approve',
    placeholder: 'Optional review note…',
  },
  {
    value: 'request_changes',
    label: 'Request changes',
    submitLabel: 'Request changes',
    placeholder: 'Explain what needs to change (optional)…',
  },
];

/** In-memory drafts survive tab/PR switches for this session, keyed by repo + PR. */
const drafts = new Map<string, ComposerDraft>();

export function reviewComposerDraftKey(repoPath: string, prNumber: number): string {
  return `${repoPath}\u0000${prNumber}`;
}

export function clearReviewComposerDrafts(): void {
  drafts.clear();
}

function readDraft(key: string): ComposerDraft {
  const existing = drafts.get(key);
  return existing ? { ...existing } : { ...EMPTY_DRAFT };
}

function accountInitials(name: string): string {
  const clean = name.replace(/^@/, '').trim();
  if (!clean) return '?';
  const parts = clean.split(/[\s._-]+/).filter(Boolean);
  return (parts.length > 1 ? `${parts[0][0]}${parts[1][0]}` : clean.slice(0, 2)).toUpperCase();
}

export interface ReviewComposerProps {
  repoPath: string;
  prNumber: number;
  account: string;
  files: ScmPrChangedFile[];
  headSha: string | null;
  repo: string;
  refName: string;
  /** Reviews (approve / request changes / review comment) are only valid on open PRs. */
  reviewEnabled?: boolean;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
  onSubmitted: (mode: ReviewComposerMode) => void | Promise<void>;
}

export function ReviewComposer({
  repoPath,
  prNumber,
  account,
  files,
  headSha,
  repo,
  refName,
  reviewEnabled = true,
  onStatusMessage,
  onSubmitted,
}: ReviewComposerProps) {
  const draftKey = reviewComposerDraftKey(repoPath, prNumber);
  const [loadedKey, setLoadedKey] = useState(draftKey);
  const [draft, setDraft] = useState<ComposerDraft>(() => readDraft(draftKey));
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keyRef = useRef(draftKey);
  keyRef.current = draftKey;
  const errorId = useId();

  // Switching PRs without unmounting must load that PR's draft (or a clean one).
  if (loadedKey !== draftKey) {
    setLoadedKey(draftKey);
    setDraft(readDraft(draftKey));
    setError(null);
    setSubmitting(false);
  }

  const activeMode: ReviewComposerMode = reviewEnabled ? draft.mode : 'discussion';
  const modeMeta = MODE_OPTIONS.find((option) => option.value === activeMode) ?? MODE_OPTIONS[0];
  const trimmedBody = draft.body.trim();
  const trimmedLine = draft.inlineLine.trim();
  const inlineTargeted = activeMode === 'discussion' && Boolean(draft.inlinePath);
  const lineValid = !inlineTargeted || (/^\d+$/.test(trimmedLine) && Number.parseInt(trimmedLine, 10) > 0);
  const bodyRequired = activeMode === 'discussion' || activeMode === 'review_comment';
  const canSubmit = !submitting && (!bodyRequired || trimmedBody.length > 0) && lineValid;

  const updateDraft = useCallback(
    (patch: Partial<ComposerDraft>) => {
      setDraft((prev) => {
        const next = { ...prev, ...patch };
        drafts.set(draftKey, next);
        return next;
      });
      if (patch.view === undefined) setError(null);
    },
    [draftKey],
  );

  const submit = async () => {
    if (submitting) return;
    if (bodyRequired && !trimmedBody) {
      setError(
        activeMode === 'review_comment'
          ? 'Write a review summary before submitting a comment review.'
          : 'Write a comment before posting.',
      );
      return;
    }
    if (inlineTargeted) {
      if (!trimmedLine) {
        setError('Enter a line number for an inline comment.');
        return;
      }
      if (!lineValid) {
        setError('Enter a valid line number for an inline comment.');
        return;
      }
    }

    setError(null);
    setSubmitting(true);
    const submitKey = draftKey;
    const mode = activeMode;

    try {
      if (mode === 'discussion') {
        const lineNum = inlineTargeted ? Number.parseInt(trimmedLine, 10) : undefined;
        await scmCommentPullRequest({
          repoPath,
          number: prNumber,
          body: trimmedBody,
          path: draft.inlinePath ?? undefined,
          line: lineNum,
          side: lineNum ? 'RIGHT' : undefined,
          commitSha: headSha ?? undefined,
        });
      } else {
        const state = mode === 'review_comment' ? 'comment' : mode;
        await scmReviewPullRequest({
          repoPath,
          number: prNumber,
          state,
          body: trimmedBody,
        });
      }
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      if (keyRef.current === submitKey) {
        setError(message);
        setSubmitting(false);
      }
      onStatusMessage(message, 'error');
      return;
    }

    drafts.delete(submitKey);
    if (keyRef.current === submitKey) {
      setDraft({ ...EMPTY_DRAFT });
      setError(null);
    }
    try {
      await onSubmitted(mode);
    } catch {
      // The parent surfaces refresh failures through its own status path.
    }
    if (keyRef.current === submitKey) setSubmitting(false);
    onStatusMessage(
      mode === 'discussion'
        ? `Posted comment on #${prNumber}`
        : `Submitted ${mode.replace('_', ' ')} review on #${prNumber}`,
      'success',
    );
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if ((event.ctrlKey || event.metaKey) && event.key === 'Enter' && !event.nativeEvent.isComposing) {
      event.preventDefault();
      void submit();
    }
  };

  const placeholder =
    activeMode === 'discussion' && draft.inlinePath
      ? `Comment on ${draft.inlinePath}${trimmedLine ? `:${trimmedLine}` : ''}…`
      : modeMeta.placeholder;

  const SubmitIcon =
    activeMode === 'approve'
      ? CheckmarkCircle01Icon
      : activeMode === 'request_changes'
        ? Alert02Icon
        : Comment01Icon;
  const submitClassName =
    activeMode === 'request_changes'
      ? 'haru-scm-btn haru-scm-btn-danger haru-scm-rc-submit'
      : 'haru-scm-btn haru-scm-btn-primary haru-scm-rc-submit';

  return (
    <section className="haru-scm-rc" aria-label="Comment and review composer">
      <span className="haru-scm-avatar-sm" aria-hidden="true">
        {accountInitials(account)}
      </span>
      <div className="haru-scm-rc-editor">
        <div className="haru-scm-rc-head">
          <select
            className="haru-scm-select haru-scm-rc-mode"
            value={activeMode}
            onChange={(event) => updateDraft({ mode: event.target.value as ReviewComposerMode })}
            aria-label="Comment mode"
            disabled={submitting}
          >
            {MODE_OPTIONS.map((option) => (
              <option
                key={option.value}
                value={option.value}
                disabled={!reviewEnabled && option.value !== 'discussion'}
              >
                {option.label}
              </option>
            ))}
          </select>
          <div className="haru-scm-rc-view-toggle" role="tablist" aria-label="Editor view">
            <button
              type="button"
              role="tab"
              aria-selected={draft.view === 'write'}
              className={draft.view === 'write' ? 'active' : ''}
              onClick={() => updateDraft({ view: 'write' })}
            >
              Write
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={draft.view === 'preview'}
              className={draft.view === 'preview' ? 'active' : ''}
              onClick={() => updateDraft({ view: 'preview' })}
            >
              Preview
            </button>
          </div>
        </div>

        {draft.view === 'preview' ? (
          <div className="haru-scm-rc-preview haru-scm-md" aria-label="Comment preview">
            {trimmedBody ? (
              <PrMarkdown
                body={draft.body}
                repo={repo}
                refName={refName}
                openExternal={(url) => void openExternalUrl(url)}
              />
            ) : (
              <div className="haru-scm-rc-preview-empty">Nothing to preview yet.</div>
            )}
          </div>
        ) : (
          <textarea
            className="haru-scm-rc-textarea"
            aria-label="Comment body"
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? errorId : undefined}
            placeholder={placeholder}
            value={draft.body}
            onChange={(event) => updateDraft({ body: event.target.value })}
            onKeyDown={handleKeyDown}
            rows={3}
            disabled={submitting}
          />
        )}

        {activeMode === 'discussion' && (
          <div className="haru-scm-rc-targets">
            <select
              className="haru-scm-select haru-scm-rc-target-file"
              value={draft.inlinePath ?? ''}
              onChange={(event) => updateDraft({ inlinePath: event.target.value || null })}
              aria-label="Target file for comment"
              disabled={submitting}
            >
              <option value="">General PR comment</option>
              {files.map((file) => (
                <option key={file.path} value={file.path}>
                  {file.path}
                </option>
              ))}
            </select>
            {draft.inlinePath && (
              <input
                type="number"
                min={1}
                className="haru-scm-mini-input haru-scm-rc-line"
                aria-label="Line number"
                aria-invalid={error && !lineValid ? true : undefined}
                placeholder="Line #"
                value={draft.inlineLine}
                onChange={(event) => updateDraft({ inlineLine: event.target.value })}
                disabled={submitting}
              />
            )}
          </div>
        )}

        {error && (
          <div id={errorId} className="haru-scm-rc-error" role="alert">
            <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.7} color="currentColor" />
            <span>{error}</span>
          </div>
        )}

        <div className="haru-scm-rc-foot">
          <span className="haru-scm-rc-hint">
            <kbd className="haru-kbd">Ctrl/⌘ + Enter</kbd>
          </span>
          <button
            type="button"
            className={submitClassName}
            disabled={!canSubmit}
            aria-busy={submitting || undefined}
            onClick={() => void submit()}
          >
            <PhosphorIcon icon={SubmitIcon} size={12} strokeWidth={1.6} color="currentColor" />
            <span>
              {submitting
                ? activeMode === 'discussion'
                  ? 'Posting…'
                  : 'Submitting…'
                : modeMeta.submitLabel}
            </span>
          </button>
        </div>
      </div>
    </section>
  );
}
