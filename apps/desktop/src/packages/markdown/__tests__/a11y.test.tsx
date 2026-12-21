// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { Markdown } from '../MarkdownRenderer';
import GenUiWidget from '../GenUIRenderer';
import { ChatCodeBlock } from '../CodeBlock';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi
    .fn()
    .mockResolvedValue('<svg xmlns="http://www.w3.org/2000/svg"><title>graph</title></svg>'),
}));

const genui = (blocks: unknown[], extra: Record<string, unknown> = {}) =>
  JSON.stringify({ blocks, ...extra });

describe('markdown accessibility', () => {
  it('scopes table headers and makes the table region keyboard scrollable', () => {
    render(<Markdown>{'| Name | N |\n| --- | --- |\n| a | 1 |'}</Markdown>);
    const headers = screen.getAllByRole('columnheader');
    expect(headers).toHaveLength(2);
    for (const th of headers) expect(th).toHaveAttribute('scope', 'col');
    expect(screen.getByRole('region', { name: 'Table' })).toHaveAttribute('tabindex', '0');
  });

  it('gives a numeric citation an accessible source name', () => {
    render(<Markdown>{'A claim [1](https://docs.example.com/a).'}</Markdown>);
    expect(screen.getByRole('button', { name: 'Source: docs.example.com' })).toBeInTheDocument();
  });

  it('announces the code copy state', () => {
    render(<ChatCodeBlock code="const a = 1;" language="ts" />);
    expect(screen.getByRole('button', { name: 'Copy code' })).toHaveAttribute(
      'aria-live',
      'polite',
    );
  });

  it('hides the line-number gutter and shell prompt from the accessibility tree', () => {
    const { container } = render(
      <ChatCodeBlock
        language="bash"
        code={Array.from({ length: 30 }, (_, i) => `line ${i}`).join('\n')}
      />,
    );
    expect(container.querySelector('.haru-code-gutter')).toHaveAttribute('aria-hidden', 'true');
    const prompt = Array.from(container.querySelectorAll('span[aria-hidden="true"]')).find(
      (node) => node.textContent === '$',
    );
    expect(prompt).toBeDefined();
  });

  it('renders a sanitized mermaid diagram as a labelled image', async () => {
    render(<ChatCodeBlock code="graph TD; A-->B" language="mermaid" />);
    await waitFor(() =>
      expect(screen.getByRole('img', { name: 'Mermaid diagram' })).toBeInTheDocument(),
    );
  });
});

describe('GenUI accessibility', () => {
  it('connects tabs to their panel', () => {
    render(
      <GenUiWidget
        closed
        source={genui([
          {
            type: 'tabs',
            items: [
              { id: 'a', label: 'Alpha', summary: 'A' },
              { id: 'b', label: 'Beta', summary: 'B' },
            ],
          },
        ])}
      />,
    );
    expect(screen.getByRole('tablist', { name: 'Widget tabs' })).toBeInTheDocument();
    const tab = screen.getByRole('tab', { name: 'Alpha' });
    expect(tab).toHaveAttribute('aria-selected', 'true');
    const panel = screen.getByRole('tabpanel');
    expect(tab).toHaveAttribute('aria-controls', panel.id);
    expect(panel).toHaveAttribute('aria-labelledby', tab.id);
  });

  it('connects an accordion header to its region', () => {
    render(
      <GenUiWidget
        closed
        source={genui([{ type: 'accordion', items: [{ title: 'One', body: 'Body' }] }])}
      />,
    );
    const header = screen.getByRole('button', { name: /One/ });
    expect(header).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(header);
    expect(header).toHaveAttribute('aria-expanded', 'true');
    const region = screen.getByRole('region', { name: 'One' });
    expect(header).toHaveAttribute('aria-controls', region.id);
  });

  it('scopes GenUI table headers', () => {
    render(
      <GenUiWidget
        closed
        source={genui([{ type: 'table', columns: ['A', 'B'], rows: [['1', '2']] }])}
      />,
    );
    for (const th of screen.getAllByRole('columnheader')) {
      expect(th).toHaveAttribute('scope', 'col');
    }
  });

  it('marks the active palette swatch as pressed', () => {
    render(
      <GenUiWidget
        closed
        source={genui([
          {
            type: 'controls',
            items: [
              {
                type: 'palette',
                var: 'palette',
                label: 'Palette',
                palettes: [{ label: 'Violet', accent: 'var(--accent)' }],
              },
            ],
          },
        ])}
      />,
    );
    const swatch = screen.getByRole('button', { name: /Violet/ });
    expect(swatch).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(swatch);
    expect(swatch).toHaveAttribute('aria-pressed', 'true');
  });

  it('labels the chart graphics as images', () => {
    render(
      <GenUiWidget
        closed
        source={genui([
          {
            type: 'chart',
            kind: 'donut',
            series: [
              { label: 'a', value: 1 },
              { label: 'b', value: 2 },
            ],
          },
        ])}
      />,
    );
    expect(screen.getByRole('img', { name: 'Donut chart' })).toBeInTheDocument();
  });
});
