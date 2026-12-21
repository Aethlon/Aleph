// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import GenUiWidget, {
  isRenderableBlock,
  parseGenUiSpec,
  MAX_GENUI_BLOCKS,
  MAX_GENUI_SOURCE_CHARS,
} from '../GenUIRenderer';

describe('GenUI malformed payloads', () => {
  it('returns null for non-JSON and non-object payloads', () => {
    expect(parseGenUiSpec('')).toBeNull();
    expect(parseGenUiSpec('not json')).toBeNull();
    expect(parseGenUiSpec('[1,2,3]')).toBeNull();
    expect(parseGenUiSpec('{"blocks":[]}')).toBeNull();
  });

  it('tolerates trailing commas', () => {
    const spec = parseGenUiSpec('{"blocks":[{"type":"text","body":"hi"},],}');
    expect(spec?.blocks).toEqual([{ type: 'text', body: 'hi' }]);
  });

  it('drops blocks that are missing the arrays their renderer needs', () => {
    const spec = parseGenUiSpec(
      JSON.stringify({
        blocks: [
          { type: 'metrics' },
          { type: 'table', columns: ['a'] },
          { type: 'flow' },
          { type: 'text', body: 'kept' },
          { type: 'unknown-widget' },
          null,
        ],
      }),
    );
    expect(spec?.blocks).toEqual([{ type: 'text', body: 'kept' }]);
  });

  it('validates block shapes', () => {
    expect(isRenderableBlock({ type: 'metrics', items: [] })).toBe(true);
    expect(isRenderableBlock({ type: 'metrics' })).toBe(false);
    expect(isRenderableBlock({ type: 'terminal', command: 'ls' })).toBe(true);
    expect(isRenderableBlock({ type: 'terminal' })).toBe(false);
    expect(isRenderableBlock('nope')).toBe(false);
  });

  it('renders malformed blocks as source without throwing', () => {
    const source = '{"blocks":[{"type":"metrics"}]}';
    const { container } = render(<GenUiWidget source={source} closed={true} />);
    // No renderable block: the widget falls back to the raw fenced source.
    expect(container.textContent).toContain('metrics');
  });

  it('caps the number of rendered blocks', () => {
    const blocks = Array.from({ length: MAX_GENUI_BLOCKS + 5 }, (_, i) => ({
      type: 'text',
      body: `block ${i}`,
    }));
    const spec = parseGenUiSpec(JSON.stringify({ blocks }));
    expect(spec?.blocks).toHaveLength(MAX_GENUI_BLOCKS);
  });

  it('refuses a source payload over the size cap', () => {
    const oversized = `{"blocks":[{"type":"text","body":"${'x'.repeat(MAX_GENUI_SOURCE_CHARS)}"}]}`;
    expect(parseGenUiSpec(oversized)).toBeNull();
  });

  it('renders a valid widget beside an invalid block', () => {
    const source = JSON.stringify({
      title: 'Mixed',
      blocks: [{ type: 'metrics' }, { type: 'text', body: 'Still here' }],
    });
    render(<GenUiWidget source={source} closed={true} />);
    expect(screen.getByText('Mixed')).toBeInTheDocument();
    expect(screen.getByText('Still here')).toBeInTheDocument();
  });
});
