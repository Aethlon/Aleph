import { useRef, useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { DictationGhost } from '../DictationGhost';

function Harness({ ghost }: { ghost: string }) {
  const ref = useRef<HTMLTextAreaElement>(null);
  const [value, setValue] = useState('draft text');
  return (
    <div>
      <textarea ref={ref} aria-label="draft" value={value} onChange={(e) => setValue(e.target.value)} />
      <DictationGhost textareaRef={ref} value={value} ghost={ghost} />
    </div>
  );
}

describe('DictationGhost', () => {
  it('renders the partial as decorative text after the draft', () => {
    const { container } = render(<Harness ghost="live words" />);
    const ghost = container.querySelector('.haru-dictation-ghost');
    expect(ghost).toBeTruthy();
    expect(ghost?.getAttribute('aria-hidden')).toBe('true');
    expect(ghost?.textContent).toContain('draft text');
    expect(ghost?.textContent).toContain('live words');
  });

  it('renders nothing without a partial and replaces the text on the next one', () => {
    const { container, rerender } = render(<Harness ghost="first guess" />);
    expect(container.querySelector('.haru-dictation-ghost-text')?.textContent).toContain('first guess');
    rerender(<Harness ghost="second guess" />);
    const text = container.querySelector('.haru-dictation-ghost-text')?.textContent ?? '';
    expect(text).toContain('second guess');
    expect(text).not.toContain('first guess');
    rerender(<Harness ghost="" />);
    expect(container.querySelector('.haru-dictation-ghost')).toBeNull();
  });

  it('hides during IME composition', () => {
    const { container } = render(<Harness ghost="composed" />);
    const field = screen.getByLabelText('draft');
    fireEvent.compositionStart(field);
    expect(container.querySelector('.haru-dictation-ghost')).toBeNull();
    fireEvent.compositionEnd(field);
    expect(container.querySelector('.haru-dictation-ghost')).toBeTruthy();
  });

  it('hides when the caret is not at the end of the draft', () => {
    const { container } = render(<Harness ghost="tail" />);
    const field = screen.getByLabelText('draft') as HTMLTextAreaElement;
    field.focus();
    field.setSelectionRange(2, 2);
    fireEvent.select(field);
    expect(container.querySelector('.haru-dictation-ghost')).toBeNull();
    field.setSelectionRange(field.value.length, field.value.length);
    fireEvent.select(field);
    expect(container.querySelector('.haru-dictation-ghost')).toBeTruthy();
  });
});
