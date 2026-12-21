import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import GenUiWidget from '../GenUIRenderer';
import { Markdown } from '../MarkdownRenderer';

const document = {
  kind: 'database',
  title: 'Haru database',
  nodes: [
    { id: 'table:users', label: 'users', items: [{ label: 'id', meta: 'INTEGER', badges: ['PK'] }] },
    { id: 'table:orgs', label: 'orgs', items: [{ label: 'id', meta: 'INTEGER', badges: ['PK'] }] },
  ],
  edges: [{ from: 'orgs', to: 'users', label: '1:N' }],
};

describe('excalidraw GenUI block', () => {
  it('renders a card document as an accessible diagram figure', async () => {
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({ blocks: [{ type: 'excalidraw', title: 'Database map', document }] })}
      />,
    );
    const figure = await screen.findByRole('figure', { name: 'Database map' });
    expect(figure).toHaveClass('excalidraw-view');
    expect(figure.querySelector('.ex-role-card')).not.toBeNull();
    expect(figure.querySelector('.ex-role-edge')).not.toBeNull();
    expect(screen.getByText('2 tables · 1 link')).toBeInTheDocument();
  });

  it('renders a raw Excalidraw scene from the shorthand root field', async () => {
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({
          excalidraw: {
            title: 'Raw scene',
            elements: [
              { id: 'a', type: 'rectangle', x: 0, y: 0, width: 80, height: 40 },
              { id: 'b', type: 'text', x: 6, y: 10, text: 'Hello', fontSize: 14 },
            ],
          },
        })}
      />,
    );
    const figure = await screen.findByRole('figure', { name: 'Raw scene' });
    expect(figure.querySelectorAll('.ex-element').length).toBeGreaterThanOrEqual(2);
  });

  it('renders a plain ```excalidraw fence in a markdown reply', async () => {
    const fence = [
      '```excalidraw',
      JSON.stringify({
        elements: [
          { id: 'a', type: 'rectangle', x: 0, y: 0, width: 120, height: 50 },
          { id: 'b', type: 'text', x: 8, y: 12, text: 'API', fontSize: 14 },
        ],
      }),
      '```',
    ].join('\n');
    render(<Markdown>{fence}</Markdown>);
    expect(await screen.findByRole('figure')).toBeInTheDocument();
  });

  it('renders an excalidraw block written as inline nodes and edges', async () => {
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({
          blocks: [
            {
              type: 'excalidraw',
              title: 'Inline map',
              nodes: [{ id: 'a', label: 'API', items: [{ label: 'routes' }] }],
              edges: [],
            },
          ],
        })}
      />,
    );
    expect(await screen.findByRole('figure', { name: 'Inline map' })).toHaveClass('excalidraw-view');
  });

  it('renders a bare elements array through the shorthand root', async () => {
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({
          excalidraw: {
            title: 'Bare elements',
            elements: [{ id: 'a', type: 'rectangle', x: 0, y: 0, width: 80, height: 40 }],
          },
        })}
      />,
    );
    expect(await screen.findByRole('figure', { name: 'Bare elements' })).toBeInTheDocument();
  });

  it('decodes a JSON-encoded widget payload', async () => {
    const inner = JSON.stringify({
      blocks: [{ type: 'excalidraw', title: 'Encoded', document }],
    });
    render(<GenUiWidget closed source={JSON.stringify(inner)} />);
    expect(await screen.findByRole('figure', { name: 'Encoded' })).toBeInTheDocument();
  });

  it('renders a widget pasted inside a routed tool envelope', async () => {
    const inner = JSON.stringify({
      blocks: [{ type: 'excalidraw', title: 'Enveloped', document }],
    });
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({ ok: true, original_chars: inner.length, output: inner })}
      />,
    );
    expect(await screen.findByRole('figure', { name: 'Enveloped' })).toBeInTheDocument();
  });

  it('renders a database document written with table aliases', async () => {
    render(
      <GenUiWidget
        closed
        source={JSON.stringify({
          tables: [
            { id: 'table:users', label: 'users', columns: [{ name: 'id', type: 'uuid' }] },
          ],
          relations: [],
        })}
      />,
    );
    expect(await screen.findByRole('figure', { name: 'Diagram' })).toHaveClass('excalidraw-view');
  });

  it('renders a json fence carrying the excalidraw shorthand', async () => {
    const fence = [
      '```json',
      JSON.stringify({ excalidraw: { title: 'From JSON fence', document } }),
      '```',
    ].join('\n');
    render(<Markdown>{fence}</Markdown>);
    expect(await screen.findByRole('figure', { name: 'From JSON fence' })).toBeInTheDocument();
  });

  it('degrades an empty payload to a note instead of a blank widget', () => {
    render(<GenUiWidget closed source={JSON.stringify({ blocks: [{ type: 'excalidraw' }] })} />);
    expect(screen.getByText(/was skipped|No renderable blocks/i)).toBeInTheDocument();
  });
});
