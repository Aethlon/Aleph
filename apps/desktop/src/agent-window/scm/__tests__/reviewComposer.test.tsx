// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

vi.mock('../../../lib/api/scm', () => ({
  scmCommentPullRequest: vi.fn(),
  scmReviewPullRequest: vi.fn(),
}));
vi.mock('../../../lib/api/system', () => ({
  openExternalUrl: vi.fn(),
}));

import { scmCommentPullRequest, scmReviewPullRequest } from '../../../lib/api/scm';
import {
  ReviewComposer,
  clearReviewComposerDrafts,
  type ReviewComposerProps,
} from '../ReviewComposer';

const commentMock = vi.mocked(scmCommentPullRequest);
const reviewMock = vi.mocked(scmReviewPullRequest);

function setup(overrides: Partial<ReviewComposerProps> = {}) {
  const onStatusMessage = vi.fn();
  const onSubmitted = vi.fn();
  const props: ReviewComposerProps = {
    repoPath: 'C:/code/haru',
    prNumber: 42,
    account: 'you',
    files: [
      {
        path: 'src/a.ts',
        previousPath: null,
        status: 'modified',
        additions: 2,
        deletions: 1,
        patch: '',
      },
    ],
    headSha: 'abc123',
    repo: 'aethlon/haru',
    refName: 'abc123',
    onStatusMessage,
    onSubmitted,
    ...overrides,
  };
  const view = render(<ReviewComposer {...props} />);
  return { ...view, props, onStatusMessage, onSubmitted };
}

describe('ReviewComposer', () => {
  beforeEach(() => {
    clearReviewComposerDrafts();
    commentMock.mockReset();
    reviewMock.mockReset();
    commentMock.mockResolvedValue(undefined);
    reviewMock.mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
  });

  it('exposes all four explicit modes and previews shared markdown without sending', () => {
    setup();
    const mode = screen.getByLabelText('Comment mode') as HTMLSelectElement;
    expect([...mode.options].map((option) => option.textContent)).toEqual([
      'Discussion comment',
      'Review comment',
      'Approve',
      'Request changes',
    ]);

    const textarea = screen.getByLabelText('Comment body');
    fireEvent.change(textarea, { target: { value: 'Looks **good** to me' } });
    fireEvent.keyDown(textarea, { key: 'Enter' });
    expect(commentMock).not.toHaveBeenCalled();
    expect(reviewMock).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('tab', { name: 'Preview' }));
    expect(screen.getByLabelText('Comment preview').querySelector('strong')?.textContent).toBe('good');
    expect(screen.queryByLabelText('Comment body')).toBeNull();
    expect(commentMock).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('tab', { name: 'Write' }));
    expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe(
      'Looks **good** to me',
    );
  });

  it('submits a targeted discussion comment with Ctrl+Enter, clears on success and reports status', async () => {
    const { onStatusMessage, onSubmitted } = setup();
    const textarea = screen.getByLabelText('Comment body');
    fireEvent.change(textarea, { target: { value: '  Please rename this  ' } });
    fireEvent.change(screen.getByLabelText('Target file for comment'), {
      target: { value: 'src/a.ts' },
    });
    const submit = screen.getByRole('button', { name: /Post comment/i }) as HTMLButtonElement;
    expect(submit.disabled).toBe(true);

    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true });
    expect(screen.getByRole('alert').textContent).toContain(
      'Enter a line number for an inline comment.',
    );
    expect(commentMock).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText('Line number'), { target: { value: '12' } });
    expect(submit.disabled).toBe(false);
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true });

    await waitFor(() => expect(commentMock).toHaveBeenCalledTimes(1));
    expect(commentMock).toHaveBeenCalledWith({
      repoPath: 'C:/code/haru',
      number: 42,
      body: 'Please rename this',
      path: 'src/a.ts',
      line: 12,
      side: 'RIGHT',
      commitSha: 'abc123',
    });
    expect(onSubmitted).toHaveBeenCalledWith('discussion');
    expect(onStatusMessage).toHaveBeenCalledWith('Posted comment on #42', 'success');
    await waitFor(() =>
      expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe(''),
    );
  });

  it('requires a summary for review comments and maps approve/request changes to review states', async () => {
    setup();
    fireEvent.change(screen.getByLabelText('Comment mode'), {
      target: { value: 'review_comment' },
    });
    expect(
      (screen.getByRole('button', { name: /Submit review/i }) as HTMLButtonElement).disabled,
    ).toBe(true);

    fireEvent.keyDown(screen.getByLabelText('Comment body'), { key: 'Enter', ctrlKey: true });
    expect(screen.getByRole('alert').textContent).toContain(
      'Write a review summary before submitting a comment review.',
    );
    expect(reviewMock).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText('Comment body'), { target: { value: 'A few notes' } });
    fireEvent.keyDown(screen.getByLabelText('Comment body'), { key: 'Enter', metaKey: true });
    await waitFor(() =>
      expect(reviewMock).toHaveBeenCalledWith({
        repoPath: 'C:/code/haru',
        number: 42,
        state: 'comment',
        body: 'A few notes',
      }),
    );

    reviewMock.mockClear();
    fireEvent.change(screen.getByLabelText('Comment mode'), { target: { value: 'approve' } });
    fireEvent.click(screen.getByRole('button', { name: /^Approve$/i }));
    await waitFor(() =>
      expect(reviewMock).toHaveBeenCalledWith({
        repoPath: 'C:/code/haru',
        number: 42,
        state: 'approve',
        body: '',
      }),
    );

    reviewMock.mockClear();
    fireEvent.change(screen.getByLabelText('Comment mode'), {
      target: { value: 'request_changes' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Request changes/i }));
    await waitFor(() =>
      expect(reviewMock).toHaveBeenCalledWith({
        repoPath: 'C:/code/haru',
        number: 42,
        state: 'request_changes',
        body: '',
      }),
    );
  });

  it('preserves an in-memory draft per repo and PR across unmounts and clears it on success', async () => {
    const first = setup();
    fireEvent.change(screen.getByLabelText('Comment mode'), { target: { value: 'approve' } });
    fireEvent.change(screen.getByLabelText('Comment body'), {
      target: { value: 'Ship it after tests' },
    });
    fireEvent.change(screen.getByLabelText('Comment mode'), { target: { value: 'discussion' } });
    fireEvent.change(screen.getByLabelText('Comment body'), { target: { value: 'Draft for #42' } });
    first.unmount();

    const second = setup();
    expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe(
      'Draft for #42',
    );
    second.unmount();

    const otherPr = setup({ prNumber: 43 });
    expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe('');
    otherPr.unmount();

    const third = setup();
    fireEvent.click(screen.getByRole('button', { name: /Post comment/i }));
    await waitFor(() =>
      expect(commentMock).toHaveBeenCalledWith(
        expect.objectContaining({ number: 42, body: 'Draft for #42' }),
      ),
    );
    await waitFor(() =>
      expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe(''),
    );
    third.unmount();

    setup();
    expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe('');
  });

  it('shows accessible error and disabled states while a submit is in flight or fails', async () => {
    let rejectSubmit: (error: Error) => void = () => {};
    commentMock.mockImplementationOnce(
      () =>
        new Promise<void>((_, reject) => {
          rejectSubmit = reject;
        }),
    );
    const { onStatusMessage } = setup();
    fireEvent.change(screen.getByLabelText('Comment body'), { target: { value: 'Keep me' } });
    const submit = screen.getByRole('button', { name: /Post comment/i }) as HTMLButtonElement;
    fireEvent.click(submit);

    await waitFor(() => expect(submit.disabled).toBe(true));
    expect(submit.getAttribute('aria-busy')).toBe('true');
    expect(submit.textContent).toContain('Posting…');

    rejectSubmit(new Error('network down'));
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('network down'));
    expect((screen.getByLabelText('Comment body') as HTMLTextAreaElement).value).toBe('Keep me');
    expect(screen.getByLabelText('Comment body').getAttribute('aria-invalid')).toBe('true');
    await waitFor(() => expect(submit.disabled).toBe(false));
    expect(onStatusMessage).toHaveBeenCalledWith('network down', 'error');
  });

  it('disables review modes for closed pull requests', () => {
    setup({ reviewEnabled: false });
    expect((screen.getByRole('option', { name: 'Approve' }) as HTMLOptionElement).disabled).toBe(
      true,
    );
    expect(
      (screen.getByRole('option', { name: 'Request changes' }) as HTMLOptionElement).disabled,
    ).toBe(true);
    expect(
      (screen.getByRole('option', { name: 'Review comment' }) as HTMLOptionElement).disabled,
    ).toBe(true);
    expect(
      (screen.getByRole('option', { name: 'Discussion comment' }) as HTMLOptionElement).disabled,
    ).toBe(false);
  });
});
