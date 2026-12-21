import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import CommentPin from '../components/CommentPin';
import type { CanvasComment } from '../model/types';

const COMMENT: CanvasComment = {
  id: 'comment-1',
  x: 120,
  y: 80,
  text: 'First note',
  frameId: null,
  createdAt: 1,
  updatedAt: 1,
};

function setup(overrides: Partial<Parameters<typeof CommentPin>[0]> = {}) {
  const props = {
    comment: COMMENT,
    index: 0,
    zoom: 1,
    active: true,
    onOpen: vi.fn(),
    onSave: vi.fn(),
    onDelete: vi.fn(),
    onClose: vi.fn(),
    ...overrides,
  };
  render(<CommentPin {...props} />);
  return props;
}

describe('CommentPin', () => {
  it('edits the note and saves the trimmed text', async () => {
    const user = userEvent.setup();
    const props = setup();
    const field = screen.getByRole('textbox', { name: 'Comment text' });
    expect(field).toHaveValue('First note');
    await user.clear(field);
    await user.type(field, '  Make the CTA bigger  ');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(props.onSave).toHaveBeenCalledWith('Make the CTA bigger');
  });

  it('saves with Enter and closes with Escape', async () => {
    const user = userEvent.setup();
    const props = setup();
    const field = screen.getByRole('textbox', { name: 'Comment text' });
    await user.clear(field);
    await user.type(field, 'Second note{Enter}');
    expect(props.onSave).toHaveBeenCalledWith('Second note');
    await user.type(field, 'More{Escape}');
    expect(props.onClose).toHaveBeenCalled();
  });

  it('deletes the note', async () => {
    const user = userEvent.setup();
    const props = setup();
    await user.click(screen.getByRole('button', { name: 'Delete comment' }));
    expect(props.onDelete).toHaveBeenCalledTimes(1);
  });

  it('does not render the popover when inactive', () => {
    setup({ active: false });
    expect(screen.queryByRole('textbox', { name: 'Comment text' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Comment 1/ })).toBeInTheDocument();
  });
});
