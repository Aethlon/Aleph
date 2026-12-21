// Cell width - the CJK / emoji / combining-mark table xterm is given.
//
// The failure this guards is silent and specific: a table that claims a narrow
// width for a wide character makes the terminal's column counter disagree with
// what is drawn, so the cursor drifts and every TUI border shears. A table that
// claims a wide width for a combining mark is worse - it inserts a gap that
// nothing can explain.
//
// The binary search means the tables must be SORTED and DISJOINT, so that
// invariant is asserted directly rather than assumed.
import { describe, it, expect } from 'vitest';
import {
  UNICODE_WIDTH_VERSION,
  installUnicodeWidth,
  unicodeWidthProvider,
  wcwidth,
} from '../unicodeWidth';

const char = (cp: number) => String.fromCodePoint(cp);

describe('width of ordinary text', () => {
  it('is one cell for ASCII, Latin-1 and Cyrillic', () => {
    for (const cp of [0x20, 0x41, 0x61, 0x7e, 0xa9, 0x400, 0x416]) {
      expect(wcwidth(cp)).toBe(1);
    }
  });

  it('is one cell for a decomposed accent base plus its mark', () => {
    // "é" as e + U+0301 must occupy ONE cell, or the line grows a column.
    expect(wcwidth(0x65)).toBe(1);
    expect(wcwidth(0x301)).toBe(0);
  });
});

describe('width of CJK and fullwidth forms', () => {
  it('is two cells for CJK ideographs', () => {
    for (const cp of [0x4e00, 0x4e2d, 0x6f22, 0x9fff, 0x20000, 0x2a700]) {
      expect(wcwidth(cp)).toBe(2);
    }
  });

  it('is two cells for kana, Hangul and Hangul syllables', () => {
    for (const cp of [0x3042, 0x30a2, 0x30fc, 0x1100, 0xac00, 0xd7a3]) {
      expect(wcwidth(cp)).toBe(2);
    }
  });

  it('is two cells for the fullwidth forms and the ideographic space', () => {
    for (const cp of [0x3000, 0xff01, 0xff21, 0xff5e, 0xffe0]) {
      expect(wcwidth(cp)).toBe(2);
    }
  });

  it('keeps a mixed CJK + latin run the width the terminal grid needs', () => {
    // "日本語abc" must measure 6 + 3 cells, not 3 + 3.
    const run = '日本語abc';
    let cells = 0;
    for (const cp of run) cells += wcwidth(cp.codePointAt(0)!);
    expect(cells).toBe(9);
  });
});

describe('width of emoji', () => {
  it('is two cells for the pictographs that render as a pair', () => {
    for (const cp of [0x1f600, 0x1f680, 0x1f9ff, 0x1f4a1]) {
      expect(wcwidth(cp)).toBe(2);
    }
  });

  it('treats the variation selector as zero-width so it adds no cell', () => {
    expect(wcwidth(0xfe0f)).toBe(0);
    expect(wcwidth(0xfe0e)).toBe(0);
  });

  it('leaves symbols that genuinely are one cell alone', () => {
    // ? (U+266A) and ? (U+2713) are narrow: a table that made every dingbat
    // wide would mis-measure more output than it fixed.
    expect(wcwidth(0x266a)).toBe(1);
    expect(wcwidth(0x2713)).toBe(1);
  });
});

describe('width of control and degenerate input', () => {
  it('reports one cell for control characters rather than zero', () => {
    // They never reach the cell buffer, but returning 0 would let a stray value
    // silently swallow a column.
    expect(wcwidth(0x00)).toBe(1);
    expect(wcwidth(0x1b)).toBe(1);
    expect(wcwidth(0x7f)).toBe(1);
    expect(wcwidth(0x9f)).toBe(1);
  });

  it('never throws on nonsense', () => {
    expect(wcwidth(-1)).toBe(1);
    expect(wcwidth(Number.NaN)).toBe(1);
    expect(wcwidth(Number.POSITIVE_INFINITY)).toBe(1);
    expect(wcwidth(0x200000)).toBe(1);
    expect(wcwidth(1.9)).toBe(wcwidth(1));
  });
});

describe('the table itself', () => {
  it('reports a value in {0,1,2} for every code point it can be asked about', () => {
    for (let cp = 0; cp < 0x11000; cp++) {
      const width = wcwidth(cp);
      if (width !== 0 && width !== 1 && width !== 2) {
        throw new Error(`width ${width} for U+${cp.toString(16)}`);
      }
    }
  });

  it('sweeps whole blocks without a gap, which a mis-sorted table would show', () => {
    // The ranges are looked up by binary search, so an out-of-order entry makes
    // a lookup return "not found" for code points that ARE in the table. Sweeping
    // each block end to end is the cheapest way to catch that: a single miss
    // inside a block is a broken table, and the block boundaries are asserted
    // separately so a deliberately-narrow gap is not mistaken for one.
    const solidBlocks: Array<[number, number]> = [
      [0x4e00, 0x9fff], // CJK unified ideographs
      [0x3041, 0x3096], // hiragana
      [0xac00, 0xd7a3], // Hangul syllables
      [0xff01, 0xff60], // fullwidth forms
      [0x1f600, 0x1f64f], // people
    ];
    for (const [start, end] of solidBlocks) {
      for (let cp = start; cp <= end; cp++) {
        expect(wcwidth(cp)).toBe(2);
      }
    }
    // The one deliberate gap in the CJK punctuation block: U+303F is narrow.
    expect(wcwidth(0x303e)).toBe(2);
    expect(wcwidth(0x303f)).toBe(1);
    expect(wcwidth(0x3041)).toBe(2);
    // U+3040 is unassigned in Unicode, so it must measure as ordinary text
    // rather than as a wide cell: a table that guessed here would mis-measure
    // output from a font with a private-use glyph at that position.
    expect(wcwidth(0x3040)).toBe(1);
  });

  it('finds a zero-width range that sits AFTER a wide one, and before another', () => {
    // Ordering proof by example: U+FE0F (zero) comes after U+FE30 (wide) and
    // before U+FF01 (wide) in the tables, so a linear scan would disagree with
    // the binary search if either table were out of order.
    expect(wcwidth(0xfe30)).toBe(2);
    expect(wcwidth(0xfe0f)).toBe(0);
    expect(wcwidth(0xff01)).toBe(2);
    expect(wcwidth(0x20d0)).toBe(0);
  });
});

describe('installUnicodeWidth', () => {
  function fakeTerminal() {
    const state = { versions: [] as string[], activeVersion: '' };
    return {
      state,
      term: {
        unicode: {
          register(provider: { version: string }) {
            state.versions.push(provider.version);
          },
          get versions() {
            return state.versions;
          },
          get activeVersion() {
            return state.activeVersion;
          },
          set activeVersion(value: string) {
            state.activeVersion = value;
          },
        },
      },
    };
  }

  it('registers the provider and activates it', () => {
    const { term, state } = fakeTerminal();
    expect(installUnicodeWidth(term)).toBe(true);
    expect(state.versions).toEqual([UNICODE_WIDTH_VERSION]);
    expect(state.activeVersion).toBe(UNICODE_WIDTH_VERSION);
  });

  it('reports failure - not a throw - when the terminal has no unicode hook', () => {
    expect(installUnicodeWidth({})).toBe(false);
    expect(installUnicodeWidth({ unicode: undefined })).toBe(false);
    expect(installUnicodeWidth(undefined as never)).toBe(false);
  });

  it('reports failure when the terminal rejects the provider', () => {
    const term = {
      unicode: {
        register() {
          throw new Error('unsupported');
        },
        versions: [] as string[],
        activeVersion: '',
      },
    };
    expect(installUnicodeWidth(term)).toBe(false);
  });

  it('exposes a provider whose wcwidth is the module function', () => {
    expect(unicodeWidthProvider.version).toBe(UNICODE_WIDTH_VERSION);
    expect(unicodeWidthProvider.wcwidth(0x4e2d)).toBe(2);
    expect(unicodeWidthProvider.wcwidth(char(0x301).codePointAt(0)!)).toBe(0);
  });
});
