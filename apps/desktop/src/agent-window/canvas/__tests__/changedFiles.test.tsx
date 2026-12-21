import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import ChangedFiles from '../ChangedFiles';

describe('ChangedFiles', () => {
  it('shows the total and per-file line counts from the thread diff', () => {
    render(
      <ChangedFiles
        files={[
          { path: 'src/a.ts', action: 'modified' },
          { path: 'src/b.ts', action: 'added' },
        ]}
        stats={{
          'src/a.ts': { additions: 12, deletions: 3 },
          'src/b.ts': { additions: 8, deletions: 0 },
        }}
      />,
    );
    expect(screen.getByText('2 files changed')).toBeTruthy();
    expect(screen.getByText('+20')).toBeTruthy();
    expect(screen.getByText('−3')).toBeTruthy();
  });
});
