import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DiffBlock } from '../DiffBlock';
import { parseUnifiedDiff } from '../diff';

const PATCH = [
  '--- a/src/app.ts',
  '+++ b/src/app.ts',
  '@@ -1,3 +1,3 @@',
  ' const a = 1;',
  '-const b = 2;',
  '+const b = 3;',
  ' export { a };',
].join('\n');

beforeEach(() => {
  localStorage.clear();
});

describe('DiffBlock', () => {
  it('collapses a hunk with its counts', async () => {
    const user = userEvent.setup();
    const { container } = render(<DiffBlock diff={parseUnifiedDiff(PATCH)} />);
    const hunkToggle = screen.getByRole('button', { name: /@@ -1,3 \+1,3 @@/ });
    expect(hunkToggle).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelectorAll('.haru-diff-row')).toHaveLength(4);
    await user.click(hunkToggle);
    expect(hunkToggle).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelectorAll('.haru-diff-row')).toHaveLength(0);
  });

  it('windows a large hunk and reveals more on demand', async () => {
    const user = userEvent.setup();
    const diff = parseUnifiedDiff(['@@ -1,300 +1,300 @@', ...Array.from({ length: 300 }, (_, i) => ` line ${i}`)].join('\n'));
    const { container } = render(<DiffBlock diff={diff} />);
    expect(container.querySelectorAll('.haru-diff-row')).toHaveLength(240);
    const more = screen.getByRole('button', { name: /show 60 more lines/i });
    await user.click(more);
    expect(container.querySelectorAll('.haru-diff-row')).toHaveLength(300);
  });

  it('never mounts a 100k-line diff synchronously', () => {
    const diff = parseUnifiedDiff(['@@ -1,100000 +1,100000 @@', ...Array.from({ length: 100_000 }, () => ' ctx')].join('\n'));
    const started = performance.now();
    const { container } = render(<DiffBlock diff={diff} />);
    const elapsed = performance.now() - started;
    console.info(`[diff-perf] render 100k-line window: ${elapsed.toFixed(1)}ms`);
    expect(container.querySelectorAll('.haru-diff-row').length).toBeLessThanOrEqual(240);
    expect(screen.getByRole('button', { name: /more lines/i })).toBeInTheDocument();
    expect(elapsed).toBeLessThan(5_000);
  });

  it('windows the file list too', async () => {
    const user = userEvent.setup();
    const source = Array.from({ length: 25 }, (_, f) =>
      [
        `diff --git a/f${f}.ts b/f${f}.ts`,
        `--- a/f${f}.ts`,
        `+++ b/f${f}.ts`,
        '@@ -1 +1 @@',
        '-a',
        '+b',
      ].join('\n'),
    ).join('\n');
    const { container } = render(<DiffBlock diff={parseUnifiedDiff(source)} />);
    expect(container.querySelectorAll('.haru-diff-file')).toHaveLength(20);
    await user.click(screen.getByRole('button', { name: /show 5 more files/i }));
    expect(container.querySelectorAll('.haru-diff-file')).toHaveLength(25);
  });

  it('gives decorated lines keyboard activation', async () => {
    const user = userEvent.setup();
    const onLine = vi.fn();
    const { container } = render(
      <DiffBlock
        diff={parseUnifiedDiff(PATCH)}
        decorateLine={(line) =>
          line.kind === 'add' ? { onClick: () => onLine(line.text), title: 'add line' } : null
        }
      />,
    );
    const row = container.querySelector('.haru-diff-row.is-add.is-clickable') as HTMLElement;
    expect(row).toHaveAttribute('role', 'button');
    expect(row).toHaveAttribute('tabindex', '0');
    row.focus();
    await user.keyboard('{Enter}');
    await user.keyboard(' ');
    expect(onLine).toHaveBeenCalledTimes(2);
    expect(onLine).toHaveBeenCalledWith('const b = 3;');
  });

  it('renders binary and truncated states instead of empty rows', () => {
    const binary = parseUnifiedDiff(
      ['diff --git a/img.png b/img.png', 'Binary files a/img.png and b/img.png differ'].join('\n'),
    );
    const { unmount } = render(<DiffBlock diff={binary} />);
    expect(screen.getByText(/binary file/i)).toBeInTheDocument();
    unmount();

    const truncated = parseUnifiedDiff(['@@ -1,3 +1,3 @@', ' a', ' b', ' c'].join('\n'), { maxLines: 2 });
    render(<DiffBlock diff={truncated} />);
    expect(screen.getByText('Diff truncated at the size limit.')).toBeInTheDocument();
    expect(screen.getByText(/this file was truncated/i)).toBeInTheDocument();
  });

  it('renders character segments in split mode too', async () => {
    const user = userEvent.setup();
    const { container } = render(<DiffBlock diff={parseUnifiedDiff(PATCH)} />);
    await user.click(screen.getByRole('button', { name: 'split' }));
    expect(container.querySelector('.haru-diff-split-row')).not.toBeNull();
    expect(container.querySelector('.haru-diff-char-add')).not.toBeNull();
    expect(container.querySelector('.haru-diff-char-del')).not.toBeNull();
  });

  it('announces the block and the layout toggles', () => {
    render(<DiffBlock diff={parseUnifiedDiff(PATCH)} />);
    expect(screen.getByRole('region', { name: 'Diff for src/app.ts' })).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'Diff layout' })).toBeInTheDocument();
    expect(screen.getByRole('group', { name: 'Inline highlighting' })).toBeInTheDocument();
  });
});
