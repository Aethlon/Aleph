import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import ToolPill from '../components/ToolPill';
import { toolForShortcut } from '../model/types';

describe('prototype tool shortcuts', () => {
  it('maps the five bare keys, case-insensitively', () => {
    expect(toolForShortcut('v')).toBe('select');
    expect(toolForShortcut('H')).toBe('hand');
    expect(toolForShortcut('i')).toBe('inspect');
    expect(toolForShortcut('c')).toBe('comment');
    expect(toolForShortcut('F')).toBe('frame');
    expect(toolForShortcut('x')).toBeNull();
    expect(toolForShortcut('Escape')).toBeNull();
  });
});

describe('ToolPill', () => {
  const setup = (tool: 'select' | 'hand' | 'inspect' | 'comment' | 'frame' = 'select') => {
    const mocks = {
      onToolChange: vi.fn(),
      onZoomIn: vi.fn(),
      onZoomOut: vi.fn(),
      onFit: vi.fn(),
      onResetZoom: vi.fn(),
    };
    render(<ToolPill tool={tool} zoom={1.25} canFit {...mocks} />);
    return mocks;
  };

  it('marks the active tool and switches on click', async () => {
    const user = userEvent.setup();
    const { onToolChange } = setup();
    expect(screen.getByRole('button', { name: 'Select tool (V)' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(screen.getByRole('button', { name: 'Hand tool (H)' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );
    await user.click(screen.getByRole('button', { name: 'Comment tool (C)' }));
    expect(onToolChange).toHaveBeenCalledWith('comment');
  });

  it('shows the zoom readout and wires the zoom controls', async () => {
    const user = userEvent.setup();
    const mocks = setup('hand');
    expect(screen.getByText('125%')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Zoom out' }));
    await user.click(screen.getByRole('button', { name: 'Zoom in' }));
    await user.click(screen.getByRole('button', { name: 'Fit frames in view' }));
    await user.click(screen.getByRole('button', { name: /Reset to 100 percent/ }));
    expect(mocks.onZoomOut).toHaveBeenCalledTimes(1);
    expect(mocks.onZoomIn).toHaveBeenCalledTimes(1);
    expect(mocks.onFit).toHaveBeenCalledTimes(1);
    expect(mocks.onResetZoom).toHaveBeenCalledTimes(1);
  });
});
