// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import GenUiWidget, {
  isRenderableBlock,
  MAX_GENUI_CARDS,
  MAX_GENUI_CARD_TEXT,
  parseGenUiSpec,
} from '../GenUIRenderer';

const genui = (blocks: unknown[]) => JSON.stringify({ blocks });

const repoMap = {
  type: 'cards',
  title: 'SimplyPDF repo map',
  cards: [
    {
      title: 'Web app',
      subtitle: 'src/routes/*, src/components/*',
      body: 'Offline-first PDF workspace UI',
      tone: 'info',
    },
    { title: 'Browser PDF engine', subtitle: 'Rust/WASM', body: 'Parses and edits', tone: 'success' },
    { title: 'Server/API', body: 'Agent runtime', tone: 'warning' },
    { title: 'Scan service', body: 'OCR pipeline', tone: 'error' },
    { title: 'Docs', body: 'Plain notes', tone: 'default' },
  ],
};

describe('GenUI block consolidation', () => {
  it('renders a terminal block through TerminalOutput', () => {
    const { container } = render(
      <GenUiWidget
        closed
        source={genui([
          { type: 'terminal', command: 'npm test', output: '3 passed', status: 'ok' },
        ])}
      />,
    );
    expect(container.querySelector('.haru-terminal-output')).not.toBeNull();
    expect(screen.getByText('npm test')).toBeInTheDocument();
    expect(screen.getByText('3 passed')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Copy command/ })).toBeInTheDocument();
  });

  it('renders the raw-source toggle through JsonViewer', () => {
    const { container } = render(
      <GenUiWidget closed source={genui([{ type: 'text', body: 'hi' }])} />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'View widget source' }));
    expect(container.querySelector('.haru-json-viewer')).not.toBeNull();
    expect(screen.getByRole('button', { name: /Copy/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Show interactive widget' }));
    expect(container.querySelector('.haru-json-viewer')).toBeNull();
  });
});

describe('GenUI cards block', () => {
  it('renders the model shape {type:"cards", cards:[…]} with one tone per card', () => {
    const { container } = render(<GenUiWidget closed source={genui([repoMap])} />);

    expect(screen.getByText('SimplyPDF repo map')).toBeInTheDocument();
    expect(screen.getByText('Web app')).toBeInTheDocument();
    expect(screen.getByText('src/routes/*, src/components/*')).toBeInTheDocument();
    expect(screen.getByText('Offline-first PDF workspace UI')).toBeInTheDocument();

    const cards = [...container.querySelectorAll('.haru-genui-card')];
    expect(cards).toHaveLength(5);
    expect(cards.map((card) => card.getAttribute('data-tone'))).toEqual([
      'info',
      'success',
      'warning',
      'error',
      'default',
    ]);
    expect(container.querySelector('.haru-genui-cards-title')?.textContent).toBe(
      'SimplyPDF repo map',
    );
  });

  it('accepts the legacy items array and body/description aliases', () => {
    expect(isRenderableBlock({ type: 'cards', cards: [{ title: 'a' }] })).toBe(true);
    expect(isRenderableBlock({ type: 'cards', items: [{ title: 'a' }] })).toBe(true);
    expect(isRenderableBlock({ type: 'cards' })).toBe(false);
    render(
      <GenUiWidget
        closed
        source={genui([{ type: 'cards', items: [{ title: 'Legacy', description: 'kept' }] }])}
      />,
    );
    expect(screen.getByText('Legacy')).toBeInTheDocument();
    expect(screen.getByText('kept')).toBeInTheDocument();
  });

  it('caps the card count and the length of each card field', () => {
    const cards = Array.from({ length: MAX_GENUI_CARDS + 4 }, (_, i) => ({
      title: `Card ${i}`,
      body: 'x'.repeat(MAX_GENUI_CARD_TEXT + 120),
    }));
    const spec = parseGenUiSpec(genui([{ type: 'cards', cards }]));
    const block = spec?.blocks[0];
    expect(block?.type).toBe('cards');
    if (block?.type !== 'cards') throw new Error('expected cards');
    expect(block.items).toHaveLength(MAX_GENUI_CARDS);
    expect(block.items[0].description?.length).toBe(MAX_GENUI_CARD_TEXT);
    expect(block.items[0].description?.endsWith('…')).toBe(true);
    expect(spec?.notes).toContain(`Only the first ${MAX_GENUI_CARDS} cards are rendered.`);
  });

  it('keeps a title-less card out instead of rendering an empty shell', () => {
    const spec = parseGenUiSpec(
      genui([{ type: 'cards', cards: [{ subtitle: 'no title' }, { title: 'Kept' }] }]),
    );
    const block = spec?.blocks[0];
    if (block?.type !== 'cards') throw new Error('expected cards');
    expect(block.items.map((card) => card.title)).toEqual(['Kept']);
  });

  it('does not mount cards while the fence is still streaming', () => {
    const partial = '{"blocks":[{"type":"cards","cards":[{"title":"Half';
    const { container } = render(<GenUiWidget closed={false} source={partial} />);
    expect(container.querySelector('.haru-genui-card')).toBeNull();
    expect(screen.getByText(/Rendering interactive UI/)).toBeInTheDocument();
  });
});

describe('GenUI unknown blocks', () => {
  it('degrades to a one-line note, not a wall of JSON', () => {
    const { container } = render(
      <GenUiWidget closed source={genui([{ type: 'holo-deck', scenes: [] }])} />,
    );
    expect(screen.getByText('Unknown block type "holo-deck" was skipped.')).toBeInTheDocument();
    expect(container.querySelector('.haru-genui')).toBeNull();
    expect(container.textContent).not.toContain('"scenes"');
    expect(container.textContent).not.toContain('"blocks"');
  });

  it('still shows unparseable source beside its error', () => {
    const { container } = render(
      <GenUiWidget closed source={'{"blocks":[{"type":"cards",'} />,
    );
    expect(screen.getByText('Invalid haru-ui block.')).toBeInTheDocument();
    expect(container.textContent).toContain('"blocks"');
  });
});
