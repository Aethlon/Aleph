import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import ChatDrawer from '../components/ChatDrawer';

const thread = vi.hoisted(() => ({
  messages: [] as unknown[],
  running: false,
  threads: [] as unknown[],
  threadId: null as string | null,
  send: vi.fn(),
  stop: vi.fn(),
  selectThread: vi.fn(),
  startNewThread: vi.fn(),
}));

vi.mock('../../../lib/agent/thread/useCanonicalThread', () => ({
  useCanonicalThread: () => thread,
}));

vi.mock('../../../components/agentic/thread/ThreadTranscript', () => ({
  default: ({ thread: value }: { thread: { messages: unknown[] } }) => (
    <div data-testid="transcript">{value.messages.length} messages</div>
  ),
}));

vi.mock('../../agent-ui/composer/ComposerTextarea', () => ({
  default: (props: {
    value: string;
    onChange: (value: string) => void;
    onSubmit?: (value: string) => void;
    ariaLabel?: string;
    placeholder?: string;
    disabled?: boolean;
  }) => (
    <textarea
      aria-label={props.ariaLabel}
      placeholder={props.placeholder}
      disabled={props.disabled}
      value={props.value}
      onChange={(event) => props.onChange(event.target.value)}
      onKeyDown={(event) => {
        if (event.key === 'Enter' && !event.shiftKey) {
          event.preventDefault();
          props.onSubmit?.(props.value);
        }
      }}
    />
  ),
}));

const CONTEXT =
  '<prototype-context>\nproject: C:/work/app\ncanvas: 1 frame, 1 comment\n</prototype-context>';

describe('ChatDrawer', () => {
  beforeEach(() => {
    thread.send.mockReset().mockResolvedValue({ ok: true, status: 'started' });
    thread.stop.mockReset();
    thread.selectThread.mockReset();
    thread.startNewThread.mockReset();
  });

  it('stays inert and off-canvas while closed', () => {
    render(
      <ChatDrawer
        open={false}
        onClose={vi.fn()}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={null}
      />,
    );
    const drawer = screen.getByLabelText('Prototype chat');
    expect(drawer).toHaveAttribute('aria-hidden', 'true');
    expect(drawer.className).not.toContain('is-open');
  });

  it('opens, shows the canvas context, and closes from its own button', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(
      <ChatDrawer
        open
        onClose={onClose}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={null}
      />,
    );
    const drawer = screen.getByLabelText('Prototype chat');
    expect(drawer).toHaveAttribute('aria-hidden', 'false');
    expect(drawer.className).toContain('is-open');
    expect(screen.getByTestId('transcript')).toHaveTextContent('0 messages');

    await user.click(screen.getByRole('button', { name: /Canvas context attached/ }));
    expect(document.querySelector('.hp-chat-context-body')?.textContent).toContain(
      '<prototype-context>',
    );

    await user.click(screen.getByRole('button', { name: 'Close prototype chat' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('seeds the draft without sending, then sends context plus the draft', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      <ChatDrawer
        open
        onClose={vi.fn()}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={null}
      />,
    );
    rerender(
      <ChatDrawer
        open
        onClose={vi.fn()}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={{ text: 'Make the CTA bigger', nonce: 1 }}
      />,
    );

    const field = screen.getByRole('textbox', { name: 'Prototype chat message' });
    expect(field).toHaveValue('Make the CTA bigger');
    expect(thread.send).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: 'Send message' }));
    expect(thread.send).toHaveBeenCalledTimes(1);
    const payload = thread.send.mock.calls[0][0] as string;
    expect(payload).toContain('<prototype-context>');
    expect(payload).toContain('Make the CTA bigger');
    expect(field).toHaveValue('');
  });

  it('ignores a repeated seed nonce', () => {
    const { rerender } = render(
      <ChatDrawer
        open
        onClose={vi.fn()}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={{ text: 'First seed', nonce: 2 }}
      />,
    );
    expect(screen.getByRole('textbox')).toHaveValue('First seed');
    rerender(
      <ChatDrawer
        open
        onClose={vi.fn()}
        projectDir="C:/work/app"
        contextText={CONTEXT}
        seed={{ text: 'Repeated', nonce: 2 }}
      />,
    );
    expect(screen.getByRole('textbox')).toHaveValue('First seed');
  });
});
