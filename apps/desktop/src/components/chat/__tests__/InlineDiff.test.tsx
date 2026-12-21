import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { InlineDiff } from '../../../packages/markdown/DiffBlock';
import { diffBeforeAfter, parseUnifiedDiff } from '../../../packages/markdown/diff';

const writeText = vi.fn().mockResolvedValue(undefined);
Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });

const PATCH = [
  '--- a/src/app.ts',
  '+++ b/src/app.ts',
  '@@ -1,3 +1,3 @@',
  ' const a = 1;',
  '-const b = 2;',
  '+const b = 3;',
  ' export { a };',
].join('\n');

/**
 * `userEvent.setup()` installs its own clipboard stub, so the mock has to be
 * re-applied after every setup for the copy path to reach it.
 */
async function setupUser() {
  const user = userEvent.setup();
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  return user;
}

beforeEach(() => {
  localStorage.clear();
});

describe('InlineDiff', () => {
  it('shows the path and the add/remove totals', () => {
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(screen.getByText('src/app.ts')).toBeInTheDocument();
    expect(screen.getAllByText('+1').length).toBeGreaterThan(0);
    expect(screen.getAllByText('−1').length).toBeGreaterThan(0);
  });

  it('renders added and removed rows with the shared token classes', () => {
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(container.querySelector('.haru-diff-row.is-add')).not.toBeNull();
    expect(container.querySelector('.haru-diff-row.is-del')).not.toBeNull();
    expect(container.textContent).toContain('const b = 2;');
    expect(container.textContent).toContain('const b = 3;');
  });

  it('shows no literal hex colour', () => {
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{3,8}\b/i);
  });

  it('collapses and expands via the file header', async () => {
    const user = userEvent.setup();
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    const toggle = screen.getByRole('button', { name: /src\/app\.ts/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(container.textContent).toContain('const b = 3;');
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(container.textContent).not.toContain('const b = 3;');
  });

  it('starts collapsed when asked', () => {
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} defaultCollapsed />);
    expect(screen.queryByText('const b = 3;')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { expanded: false })).toBeInTheDocument();
  });

  it('switches to a side-by-side layout', async () => {
    const user = userEvent.setup();
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    await user.click(screen.getByRole('button', { name: 'split' }));
    // Both revisions are shown, each in its own column.
    expect(container.querySelectorAll('.haru-diff-split-row').length).toBeGreaterThan(0);
    expect(container.textContent).toContain('const b = 2;');
    expect(screen.getByRole('button', { name: 'unified' })).toBeInTheDocument();
  });

  it('highlights character-level changes by default', () => {
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(container.querySelector('.haru-diff-char-add')).not.toBeNull();
    expect(container.querySelector('.haru-diff-char-del')).not.toBeNull();
  });

  it('switches inline granularity to words and off', async () => {
    const user = userEvent.setup();
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    await user.click(screen.getByRole('button', { name: 'Word' }));
    expect(container.querySelector('.haru-diff-word-add')).not.toBeNull();
    expect(container.querySelector('.haru-diff-char-add')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Off' }));
    expect(container.querySelector('.haru-diff-word-add')).toBeNull();
    expect(container.querySelector('.haru-diff-char-add')).toBeNull();
  });

  it('keeps emoji whole in character segments', () => {
    const patch = ['@@ -1 +1 @@', '-const e = "🌍";', '+const e = "🌎";'].join('\n');
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(patch)} />);
    expect(container.querySelector('.haru-diff-char-del')?.textContent).toBe('🌍');
    expect(container.querySelector('.haru-diff-char-add')?.textContent).toBe('🌎');
  });

  it('reads and persists the inline mode preference', async () => {
    localStorage.setItem('haru-diff-inline-mode', 'off');
    const user = userEvent.setup();
    const { container } = render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(container.querySelector('.haru-diff-char-add')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Character' }));
    expect(localStorage.getItem('haru-diff-inline-mode')).toBe('char');
  });

  it('exposes the toggles as accessible segmented groups', () => {
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(screen.getByRole('group', { name: 'Diff layout' })).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'Inline highlighting' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Character' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('reports a copy success', async () => {
    writeText.mockReset().mockResolvedValue(undefined);
    const user = await setupUser();
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    await user.click(screen.getByRole('button', { name: /copy diff/i }));
    expect(await screen.findByText('copied')).toBeInTheDocument();
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining('@@ -1,3 +1,3 @@'));
  });

  it('reports a copy failure instead of claiming success', async () => {
    writeText.mockReset().mockRejectedValue(new Error('denied'));
    const user = await setupUser();
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    await user.click(screen.getByRole('button', { name: /copy diff/i }));
    expect(await screen.findByText('copy failed')).toBeInTheDocument();
    expect(screen.queryByText('copied')).not.toBeInTheDocument();
  });

  it('hides the git hand-off when no callback is supplied', () => {
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} />);
    expect(screen.queryByRole('button', { name: /git/i })).not.toBeInTheDocument();
  });

  it('hands the diff off to the git tab', async () => {
    const user = userEvent.setup();
    const onOpenInGit = vi.fn();
    render(<InlineDiff diff={parseUnifiedDiff(PATCH)} onOpenInGit={onOpenInGit} />);
    await user.click(screen.getByRole('button', { name: /full diff/i }));
    expect(onOpenInGit).toHaveBeenCalledWith('src/app.ts');
  });

  it('says so when there is nothing to show', () => {
    render(<InlineDiff diff={diffBeforeAfter('same', 'same')} />);
    expect(screen.getByText('no changes')).toBeInTheDocument();
  });

  it('uses a path supplied by the caller over the diff header', () => {
    render(<InlineDiff diff={diffBeforeAfter('a', 'b')} path="src/only.ts" />);
    expect(screen.getByText('src/only.ts')).toBeInTheDocument();
  });

  it('drops the split toggle for a diff with no changed lines to pair', () => {
    render(
      <InlineDiff
        diff={{ files: [], hunks: [], added: 0, removed: 0, headerless: false }}
        path="x.ts"
      />,
    );
    expect(screen.queryByRole('button', { name: 'split' })).not.toBeInTheDocument();
  });
});
