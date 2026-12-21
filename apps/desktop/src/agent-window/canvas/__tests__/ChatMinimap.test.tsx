import { fireEvent, render, screen } from '@testing-library/react';
import { useRef } from 'react';
import { describe, expect, it, vi } from 'vitest';
import ChatMinimap from '../ChatMinimap';

const messages = [
  { key: 'first', text: 'First prompt', reply: 'First reply' },
  { key: 'second', text: 'Second prompt' },
];

function TestThread({ onJump }: { onJump: (key: string) => void }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  return (
    <>
      <div ref={scrollRef}>
        {messages.map((message) => <p key={message.key} data-thread-key={message.key}>{message.text}</p>)}
      </div>
      <ChatMinimap messages={messages} scrollRef={scrollRef} onJump={onJump} />
    </>
  );
}

describe('ChatMinimap', () => {
  it('previews the focused message without moving the current marker, then jumps on activation', () => {
    const jump = vi.fn();
    render(<TestThread onJump={jump} />);
    const first = screen.getByRole('button', { name: /First prompt/ });
    const second = screen.getByRole('button', { name: /Second prompt/ });

    expect(second.getAttribute('aria-current')).toBe('location');
    expect(second.getAttribute('data-distance')).toBe('0');
    second.focus();
    fireEvent.keyDown(second, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(first);
    expect(screen.getByText('First reply')).toBeTruthy();
    expect(second.getAttribute('aria-current')).toBe('location');
    expect(first.getAttribute('data-distance')).toBe('0');
    expect(second.getAttribute('data-distance')).toBe('1');

    fireEvent.click(first);
    expect(jump).toHaveBeenCalledWith('first');
    expect(screen.queryByText('First reply')).toBeNull();
    expect(second.getAttribute('data-distance')).toBe('0');
  });
});
