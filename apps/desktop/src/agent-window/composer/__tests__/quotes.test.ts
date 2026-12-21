import { describe, expect, it } from 'vitest';
import { buildQuoteBlock, shouldHoldQuoteOnly } from '../quotes';

describe('composer quote helpers', () => {
  it('prefixes every line of a quote', () => {
    expect(buildQuoteBlock([{ id: 'q1', text: 'first\nsecond', comment: '' }])).toBe('> first\n> second');
  });

  it('appends a saved comment after the quote', () => {
    expect(buildQuoteBlock([{ id: 'q1', text: 'excerpt', comment: '  explain this  ' }])).toBe(
      '> excerpt\n\nexplain this',
    );
  });

  it('separates multiple quotes with a blank line', () => {
    expect(
      buildQuoteBlock([
        { id: 'q1', text: 'one', comment: '' },
        { id: 'q2', text: 'two', comment: 'note' },
      ]),
    ).toBe('> one\n\n> two\n\nnote');
  });

  it('holds a quote-only prompt instead of sending it', () => {
    expect(shouldHoldQuoteOnly('', 0, 1)).toBe(true);
    expect(shouldHoldQuoteOnly('   ', 0, 2)).toBe(true);
  });

  it('sends once the prompt has an instruction or a file', () => {
    expect(shouldHoldQuoteOnly('do this', 0, 1)).toBe(false);
    expect(shouldHoldQuoteOnly('', 1, 1)).toBe(false);
    expect(shouldHoldQuoteOnly('', 0, 0)).toBe(false);
  });
});
