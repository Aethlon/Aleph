import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { ProgressTracker, type ProgressStep } from '../ProgressTracker';

describe('ProgressTracker', () => {
  const initial: ProgressStep[] = [
    { id: 'one', label: 'Connect repo', done: true },
    { id: 'two', label: 'Build index', done: false },
    { id: 'three', label: 'Verify preview', done: false },
  ];

  it('tracks completed count and toggles checkboxes with callback', () => {
    const onChange = vi.fn();
    render(<ProgressTracker title="Launch checklist" steps={initial} onChange={onChange} />);

    expect(screen.getByText('Launch checklist')).toBeInTheDocument();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '1');
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuemax', '3');

    const second = screen.getByRole('checkbox', { name: /Build index/i });
    expect(second).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(second);

    expect(second).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '2');
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange.mock.calls[0][0].find((s: ProgressStep) => s.id === 'two')?.done).toBe(true);
  });
});
