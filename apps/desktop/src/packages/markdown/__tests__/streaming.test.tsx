// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { StreamingMarkdown } from '../StreamingMarkdown';

vi.mock('../../../components/MermaidDiagram', () => ({
  default: ({ code }: { code: string }) => <div data-testid="mermaid">{code}</div>,
}));

describe('StreamingMarkdown', () => {
  it('renders a half-written fence as code instead of throwing', () => {
    render(<StreamingMarkdown>{'# Title\n\n```ts\nconst a = 1;'}</StreamingMarkdown>);
    expect(screen.getByRole('heading', { name: 'Title' })).toBeInTheDocument();
    expect(screen.getByText(/const a = 1;/)).toBeInTheDocument();
  });

  it('keeps a partial agent envelope quiet', () => {
    render(<StreamingMarkdown>{'{"explanation":"Working on the routing issue'}</StreamingMarkdown>);
    expect(screen.getByText(/Writing result/)).toBeInTheDocument();
  });

  it('uses the canonical Loader for the pending states', () => {
    const report = render(
      <StreamingMarkdown>{'{"explanation":"Working on the routing issue'}</StreamingMarkdown>,
    );
    expect(report.container.querySelector('.haru-loader.haru-progress-dots')).not.toBeNull();
    report.unmount();

    const widget = render(
      <StreamingMarkdown>{'```haru-ui\n{"title":"Live","blocks":[{"type":"text","body":"Hi"}'}</StreamingMarkdown>,
    );
    expect(widget.container.querySelector('.haru-loader.haru-progress-dots')).not.toBeNull();
  });

  it('shows a pending haru-ui widget while the fence is open', () => {
    render(
      <StreamingMarkdown>{'```haru-ui\n{"title":"Live","blocks":[{"type":"text","body":"Hi"}'}</StreamingMarkdown>,
    );
    expect(screen.getByText(/Rendering interactive UI/)).toBeInTheDocument();
  });

  it('does not throw on an unbalanced list or table mid-stream', () => {
    const partial = ['- one', '  - two', '', '| a | b |', '| --- |', '| 1 |'].join('\n');
    render(<StreamingMarkdown>{partial}</StreamingMarkdown>);
    expect(screen.getByText('one')).toBeInTheDocument();
  });

  it('keeps half-written inline constructs literal', () => {
    const { container } = render(
      <StreamingMarkdown>{'A [link](https://exa and ![shot](assets/pi and **bold'}</StreamingMarkdown>,
    );
    expect(container.textContent).toContain('[link]');
    expect(container.textContent).toContain('![shot]');
    expect(container.textContent).toContain('**bold');
  });

  it('marks the container busy while streaming', () => {
    const { container } = render(<StreamingMarkdown>{'hello'}</StreamingMarkdown>);
    expect(container.querySelector('.haru-md-streaming')).toHaveAttribute('aria-busy', 'true');
  });
});
