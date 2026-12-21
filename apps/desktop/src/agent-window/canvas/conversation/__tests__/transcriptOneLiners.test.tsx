// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { Bubble, ToolActivity, WorkBurst } from '../Transcript';
import { ToolTrace } from '../../../../components/ai-elements/tool-trace';
import { Reasoning } from '../../../../components/ai-elements/reasoning';
import type { ThreadMessage } from '../conversationModel';

/**
 * Tool work reads as a bare log: one ultra-light line per call, the target in
 * front and the arguments muted, with the full output behind the line itself.
 * Adjacent commands share a disclosure without folding unrelated activity.
 */

describe('tool one-liners', () => {
  it('renders edit, read and run calls as their own lines', () => {
    render(
      <ToolActivity
        tools={[
          { name: 'edit_file', status: 'ok', input: { path: 'C:/repo/src/thinking-selector.tsx' } },
          { name: 'read_file', status: 'ok', input: { path: 'C:/repo/src/thinking-selector.tsx', offset: 158, limit: 55 } },
          { name: 'run_command', status: 'ok', input: { command: 'python -m unittest discover -s tests' } },
        ]}
      />,
    );

    expect(screen.getByText('Edited')).toBeInTheDocument();
    expect(screen.getByText('Read')).toBeInTheDocument();
    expect(screen.getByText('Shell')).toBeInTheDocument();
    expect(screen.getAllByText('thinking-selector.tsx')).toHaveLength(2);
    expect(screen.getByText('offset=158 limit=55')).toBeInTheDocument();
    expect(screen.getByText(/python -m unittest/)).toBeInTheDocument();
    expect(document.querySelectorAll('.haru-tool-trace')).toHaveLength(3);
  });

  it('groups commands across turns, leaving reads and commentary visible', () => {
    const messages: ThreadMessage[] = [
      {
        key: 'a1',
        role: 'assistant',
        content: '',
        ts: 1,
        tools: [{ name: 'read_file', status: 'ok', input: { path: 'parser.ts' } }],
      },
      {
        key: 'a2',
        role: 'assistant',
        content: '',
        ts: 2,
        tools: [{ name: 'run_command', status: 'ok', input: { command: 'npm run test' } }],
      },
      {
        key: 'a3', role: 'assistant', content: '', ts: 3,
        events: [
          { kind: 'reasoning', text: 'Checking build', duration_ms: 3200 },
          { kind: 'tool', tool: { name: 'bash', status: 'failed', input: { command: 'npm run build' }, output: 'Build failed\ncompiler details' } },
          { kind: 'commentary', text: 'Checking the logs.' },
          { kind: 'tool', tool: { name: 'shell', status: 'running', input: { command: 'pwd' } } },
        ],
      },
    ];

    render(<WorkBurst messages={messages} baseDir="" />);

    const summary = screen.getByRole('button', { name: /Ran 2 commands.*1 failed/ });
    expect(screen.getByText('3s')).toBeInTheDocument();
    expect(screen.queryByText(/compiler details/)).toBeNull();
    fireEvent.click(summary);
    expect(summary).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('3s')).toBeNull();
    expect(screen.queryByText('npm run test')).toBeNull();
    expect(screen.getByText('Read')).toBeInTheDocument();
    expect(screen.getByText('Checking the logs.')).toBeInTheDocument();
    expect(screen.getByText('Running 1 command')).toBeInTheDocument();
    fireEvent.click(summary);
    fireEvent.click(screen.getByRole('button', { name: /Shell.*npm run build/ }));
    expect(screen.getByText(/compiler details/)).toBeInTheDocument();
  });

  it('still opens to the tool output when the line is clicked', () => {
    const { container } = render(
      <ToolTrace
        tool={{
          name: 'read_file',
          status: 'ok',
          input: { path: 'thinking-selector.tsx', offset: 158, limit: 55 },
          output: 'line one\nline two',
        }}
      />,
    );

    expect(container.querySelector('.haru-terminal-output')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /Read/ }));

    const output = container.querySelector('.haru-terminal-output');
    expect(output).toBeTruthy();
    expect(output?.textContent).toContain('line one');
    expect(output?.textContent).toContain('line two');
  });

  it('keeps a failed tool reason readable even after the details close', () => {
    const { container } = render(
      <ToolTrace
        tool={{
          name: 'read_file',
          status: 'failed',
          input: { path: 'missing.ts' },
          output: 'Tool error: file not found',
        }}
      />,
    );

    expect(container.querySelector('.haru-tool-error-reason')?.textContent).toContain('file not found');
    expect(container.querySelector('.haru-terminal-output')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /Read/ }));
    expect(container.querySelector('.haru-terminal-output')?.textContent).toContain('file not found');

    fireEvent.click(screen.getByRole('button', { name: /Read/ }));

    expect(container.querySelector('.haru-terminal-output')).toBeNull();
    expect(container.querySelector('.haru-tool-error-reason')?.textContent).toContain('file not found');
  });
});

describe('reasoning one-liner', () => {
  it('shows Thought with its duration, collapsed until opened', () => {
    render(<Reasoning text="pondering the selector" durationSec={1} />);

    expect(screen.getByText('Thought')).toBeInTheDocument();
    expect(screen.getByText('1s')).toBeInTheDocument();
    expect(screen.queryByText('pondering the selector')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /Thought/ }));
    expect(screen.getByText('pondering the selector')).toBeInTheDocument();
  });
});

describe('message rendering', () => {
  it('renders plain prose unchanged and hides usage metrics by default', () => {
    const { container } = render(
      <Bubble
        message={{
          key: 'assistant:1',
          role: 'assistant',
          content: 'The parser is fine.',
          ts: 1,
          showActions: true,
          usage: { completion_tokens: 1200, total_tokens: 4000, duration_ms: 2000, task_ms: 5000 },
        }}
      />,
    );

    expect(screen.getByText('The parser is fine.')).toBeInTheDocument();
    expect(container.querySelector('.haw-msg-stats')).toBeNull();
    expect(screen.queryByText(/tok\/s/)).toBeNull();
  });

  it('renders a user message as its text', () => {
    render(<Bubble message={{ key: 'user:1', role: 'user', content: 'hello there', ts: 1 }} />);
    expect(screen.getByText('hello there')).toBeInTheDocument();
  });
});
