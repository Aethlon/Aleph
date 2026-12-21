import { describe, expect, it } from 'vitest';
import { collectSources, parseModelSources } from '../sources';

describe('parseModelSources', () => {
  it('reads provider citations projected into parts.sources', () => {
    expect(
      parseModelSources({
        sources: [
          { url: 'https://example.com/a', title: 'A' },
          { url: 'https://example.com/a', title: 'duplicate' },
          { url: 'http://localhost:3000/private' },
          { url: 'not a url' },
        ],
      }),
    ).toEqual([{ url: 'https://example.com/a', title: 'A' }]);
  });

  it('returns nothing for missing or malformed parts', () => {
    expect(parseModelSources(null)).toEqual([]);
    expect(parseModelSources({})).toEqual([]);
    expect(parseModelSources({ sources: 'nope' })).toEqual([]);
  });
});

describe('collectSources', () => {
  it('dedupes and normalises URLs from tool output', () => {
    const sources = collectSources([
      'Found https://example.com/a and https://example.com/a again.',
      'Also https://docs.haru.dev/guide,',
    ]);
    expect(sources.map((source) => source.url)).toEqual([
      'https://example.com/a',
      'https://docs.haru.dev/guide',
    ]);
    expect(sources[0].title).toBe('example.com');
  });

  it('drops loopback and non-http links', () => {
    const sources = collectSources([
      'http://localhost:1420/app http://127.0.0.1:3000/x asset://localhost/a.png file:///C:/x',
    ]);
    expect(sources).toEqual([]);
  });

  it('caps the list so a noisy search cannot flood the reply', () => {
    const text = Array.from({ length: 12 }, (_, i) => `https://example.com/${i}`).join(' ');
    expect(collectSources([text], 4)).toHaveLength(4);
  });

  it('ignores empty input', () => {
    expect(collectSources(['', '   '])).toEqual([]);
  });
});
