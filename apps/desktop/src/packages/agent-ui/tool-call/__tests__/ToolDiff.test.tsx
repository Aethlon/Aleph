import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import ToolDiff from '../ToolDiff';

describe('ToolDiff', () => {
  it('bounds the mounted rows while keeping the true totals', () => {
    const diff = Array.from({ length: 5_000 }, (_, index) => `+line ${index}`).join('\n');
    const { container } = render(<ToolDiff diff={diff} filePath="src/big.ts" />);
    expect(container.querySelectorAll('.haru-au-diff-line')).toHaveLength(1_501);
    expect(screen.getByText('3500 more lines not shown')).toBeInTheDocument();
    expect(screen.getByText('+5000')).toBeInTheDocument();
    expect(container.querySelector('.haru-au-diff')).toHaveAttribute(
      'aria-label',
      'Diff for src/big.ts: 5000 additions, 0 deletions',
    );
  });

  it('says an empty diff is empty instead of drawing a box', () => {
    const { container } = render(<ToolDiff diff="  " emptyLabel="Nothing changed." />);
    expect(screen.getByText('Nothing changed.')).toBeInTheDocument();
    expect(container.querySelector('.haru-au-diff')).toBeNull();
  });

  it('classifies lines from the text itself', () => {
    const { container } = render(
      <ToolDiff diff={'diff --git a/a b/a\n@@ -1 +1 @@\n-old\n+new\n context'} />,
    );
    const kinds = Array.from(container.querySelectorAll('.haru-au-diff-line')).map((line) =>
      line.getAttribute('data-kind'),
    );
    expect(kinds).toEqual(['meta', 'hunk', 'remove', 'add', 'context']);
  });
});
