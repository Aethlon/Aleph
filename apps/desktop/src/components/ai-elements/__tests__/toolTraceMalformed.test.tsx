import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';

vi.mock('../../../store/agentRunStore', () => ({
  useAgentRunStore: (selector: (state: { runs: unknown[] }) => unknown) => selector({ runs: [] }),
}));

import { ToolTrace } from '../tool-trace';

function diagramFence(): string {
  return [
    '```genui',
    JSON.stringify({
      blocks: [
        {
          type: 'excalidraw',
          title: 'DB',
          document: {
            nodes: [{ id: 'users', label: 'users', items: [{ label: 'id', meta: 'INTEGER', badges: ['PK'] }] }],
            edges: [],
          },
        },
      ],
    }),
    '```',
    'Saved as artifact art-1.',
  ].join('\n');
}

describe('ToolTrace malformed tool input', () => {
  it('renders a circular argument value instead of throwing', () => {
    const cyclic: Record<string, unknown> = { name: 'loop' };
    cyclic.self = cyclic;
    render(<ToolTrace tool={{ name: 'mystery_tool', status: 'completed', input: { cyclic } }} />);
    fireEvent.click(screen.getByRole('button'));
    expect(screen.getByText(/unreadable value/)).toBeInTheDocument();
  });

  it('renders a diagram returned by a tool as a widget, not raw JSON', async () => {
    const fence = diagramFence();
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: fence }} />);
    const figure = await screen.findByRole('figure', { name: 'DB' });
    expect(figure).toHaveClass('excalidraw-view');
    expect(document.querySelector('.haru-terminal-output')).toBeNull();
  });

  it('renders the diagram through the router envelope', async () => {
    const envelope = JSON.stringify({
      ok: true,
      output: diagramFence(),
      truncated: false,
      original_chars: 900,
    });
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: envelope }} />);
    expect(await screen.findByRole('figure', { name: 'DB' })).toHaveClass('excalidraw-view');
  });

  it('renders the diagram through a nested tool-result envelope', async () => {
    const envelope = JSON.stringify({
      ok: true,
      original_chars: 900,
      output: {
        haru_tool_result: true,
        output: diagramFence(),
        outcome: 'succeeded',
      },
    });
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: envelope }} />);
    expect(await screen.findByRole('figure', { name: 'DB' })).toHaveClass('excalidraw-view');
  });

  it('renders a diagram whose fence is JSON-escaped', async () => {
    render(
      <ToolTrace
        tool={{ name: 'diagram', status: 'completed', output: JSON.stringify(diagramFence()) }}
      />,
    );
    expect(await screen.findByRole('figure', { name: 'DB' })).toHaveClass('excalidraw-view');
  });

  it('accepts an upper-case fence language and an info string', async () => {
    const fence = diagramFence().replace('```genui', '```GenUI json');
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: fence }} />);
    expect(await screen.findByRole('figure', { name: 'DB' })).toHaveClass('excalidraw-view');
  });

  it('keeps a clipped diagram fence as an artifact reference', () => {
    const clipped = [
      '```genui',
      '{"blocks":[{"artifactId":"art-9","document":{"nodes":[{"id":"users","label":"users"',
    ].join('\n');
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: clipped }} />);
    expect(screen.getByText(/art-9/)).toBeInTheDocument();
    expect(screen.getByText(/Diagram/)).toBeInTheDocument();
    expect(document.querySelector('.haru-terminal-output')).toBeNull();
  });

  it('names the artifact when a closed diagram fence is cut in the middle', () => {
    const broken = [
      '```genui',
      '{"blocks":[{"artifactId":"art-3","title":"Cut","document":{"nodes":[',
      '```',
    ].join('\n');
    render(<ToolTrace tool={{ name: 'diagram', status: 'completed', output: broken }} />);
    expect(screen.getByText(/art-3/)).toBeInTheDocument();
    expect(screen.getByText(/Cut/)).toBeInTheDocument();
    expect(document.querySelector('.haru-genui')).toBeNull();
  });

  it('bounds one huge argument value', () => {
    render(
      <ToolTrace
        tool={{ name: 'mystery_tool', status: 'completed', input: { blob: 'x'.repeat(20_000) } }}
      />,
    );
    fireEvent.click(screen.getByRole('button'));
    const pre = document.querySelector('.haru-tool-input');
    expect(pre?.textContent?.length).toBeLessThan(5_000);
  });
});
