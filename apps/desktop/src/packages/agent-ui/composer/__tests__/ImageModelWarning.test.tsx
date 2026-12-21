import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import ImageModelWarning from '../ImageModelWarning';

describe('ImageModelWarning', () => {
  it('shows one compact line and opens the model picker without blocking', () => {
    const onChooseModel = vi.fn();
    render(<ImageModelWarning modelId="deepseek-chat" onChooseModel={onChooseModel} />);
    expect(screen.getByRole('status')).toHaveTextContent('deepseek-chat cannot read images.');
    // It is an advisory line: no send/disable control lives here.
    expect(screen.queryByRole('button', { name: /send/i })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Choose a vision model' }));
    expect(onChooseModel).toHaveBeenCalledTimes(1);
  });
});
