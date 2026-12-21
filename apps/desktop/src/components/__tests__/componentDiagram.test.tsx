// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

vi.mock('../../lib/api/components', async () => {
  const actual = await vi.importActual<typeof import('../../lib/api/components')>('../../lib/api/components');
  return {
    ...actual,
    componentPreviewDocument: vi.fn(async () => 'http://127.0.0.1:4100/preview.html'),
  };
});

import ComponentDiagram from '../ComponentDiagram';
import { Markdown } from '../chat/render-markdown';

describe('ComponentDiagram & chat component blocks', () => {
  it('renders an inline preview iframe, toggles Code mode, and opens canvas', async () => {
    const onOpenInCanvas = vi.fn();
    render(
      <ComponentDiagram
        title="Progress Tracker"
        files={[
          { path: 'index.html', content: '<div id="app">Hello UI</div>' },
          { path: 'styles.css', content: '.card { color: red; }' },
        ]}
        onOpenInCanvas={onOpenInCanvas}
      />,
    );

    const frame = await waitFor(
      () => screen.getByTitle('Progress Tracker component preview') as HTMLIFrameElement,
    );
    expect(frame.getAttribute('src')).toBe('http://127.0.0.1:4100/preview.html');

    fireEvent.click(screen.getByRole('button', { name: 'Code' }));
    expect(screen.getByText(/Hello UI/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: /Canvas/i }));
    expect(onOpenInCanvas).toHaveBeenCalledTimes(1);
  });

  it('wires the request-change control to onRequestChange', async () => {
    const onRequestChange = vi.fn();
    render(
      <ComponentDiagram
        title="Progress Tracker"
        files={[{ path: 'index.html', content: '<div>Hello UI</div>' }]}
        onRequestChange={onRequestChange}
      />,
    );

    fireEvent.click(screen.getByRole('button', { name: 'Request a change' }));
    fireEvent.change(screen.getByLabelText('Describe the change'), {
      target: { value: 'Make the header blue' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Send change request' }));

    expect(onRequestChange).toHaveBeenCalledTimes(1);
    const prompt = onRequestChange.mock.calls[0][0] as string;
    expect(prompt).toContain('Progress Tracker');
    expect(prompt).toContain('Make the header blue');
  });

  it('routes fenced tsx-preview blocks in chat markdown to ComponentDiagram', async () => {
    const md = [
      'Here is a preview:',
      '',
      '```tsx-preview',
      'export function StatusPill() { return <span>Online</span>; }',
      '```',
    ].join('\n');

    const { container } = render(<Markdown>{md}</Markdown>);
    await waitFor(() => {
      expect(container.querySelector('.haru-component-chat-frame')).not.toBeNull();
    });
  });
});
