import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import StatusBar from '../status/StatusBar';
import StatusBarItem from '../status/StatusBarItem';

describe('StatusBar', () => {
  it('renders a labelled status region with start and end groups', () => {
    render(
      <StatusBar ariaLabel="Workspace status" end={<span>right</span>}>
        <span>left</span>
      </StatusBar>,
    );
    const bar = screen.getByRole('status', { name: 'Workspace status' });
    expect(bar).toBeInTheDocument();
    expect(bar.querySelector('[data-align="start"]')?.textContent).toBe('left');
    expect(bar.querySelector('[data-align="end"]')?.textContent).toBe('right');
  });

  it('announces changes only when live', () => {
    const { rerender } = render(<StatusBar>idle</StatusBar>);
    expect(screen.getByRole('status').getAttribute('aria-live')).toBeNull();
    rerender(<StatusBar live>running</StatusBar>);
    expect(screen.getByRole('status').getAttribute('aria-live')).toBe('polite');
  });
});

describe('StatusBarItem', () => {
  it('is a plain span with a tone until it gets an action', () => {
    const { rerender } = render(<StatusBarItem tone="success">ready</StatusBarItem>);
    expect(screen.getByText('ready').tagName).toBe('SPAN');
    expect(screen.getByText('ready').getAttribute('data-tone')).toBe('success');

    const onSelect = vi.fn();
    rerender(
      <StatusBarItem tone="accent" pressed onSelect={onSelect}>
        agents
      </StatusBarItem>,
    );
    const button = screen.getByRole('button', { name: /agents/ });
    expect(button.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(button);
    expect(onSelect).toHaveBeenCalledTimes(1);
  });
});
