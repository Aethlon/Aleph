// Correct cell width for CJK, emoji and combining marks.
//
// xterm 5.3 ships a wcwidth implementation, but it follows the *original* 1993
// East Asian Width table: CJK ideographs, Hangul, kana and fullwidth forms are
// all measured as ONE cell. A terminal rendering `???` therefore loses a
// column per character, the cursor drifts left of the real column, and every
// TUI that draws a box border (cargo, npm, pytest, vim statuslines) shears apart.
// Same for emoji, and same in the other direction: a combining mark counted as
// its own cell pushes the rest of the line right.
//
// `xterm-addon-unicode11` exists for this, but it is not in `package.json` and
// adding a dependency is not this feature's call. xterm 5.3 does expose the
// extension point the addon itself uses - `Terminal.unicode.register()` with an
// `IUnicodeVersionProvider` - so the width table lives here instead, as a pure,
// testable module plus a two-line installer.
//
// The table is deliberately a CURATED range list, not a copy of Unicode's
// UCD: what a terminal needs is East Asian Wide/Fullwidth + emoji presentation
// vs. combining marks, and those are stable ranges that have not moved in years.
// Ranges are sorted and non-overlapping, so the lookup is a binary search.

/** Reported as the version so a caller can see which table is active. */
export const UNICODE_WIDTH_VERSION = 'haru-cjk-v1';

/** Inclusive `[start, end]` code point range. */
type Range = readonly [number, number];

/**
 * Zero-width: combining marks, format characters and the variation selectors.
 *
 * These attach to the PREVIOUS cell. Counting one as a cell is the classic way
 * a terminal's column count drifts right on decomposed text ("e" + U+0301).
 */
const ZERO_WIDTH: readonly Range[] = [
  [0x0000, 0x001f], // C0 controls
  [0x007f, 0x009f], // DEL + C1 controls
  [0x0300, 0x036f], // Combining Diacritical Marks
  [0x0483, 0x0489], // Cyrillic combining
  [0x0591, 0x05bd], // Hebrew points
  [0x05bf, 0x05bf],
  [0x05c1, 0x05c2],
  [0x05c4, 0x05c5],
  [0x05c7, 0x05c7],
  [0x0610, 0x061a], // Arabic marks
  [0x064b, 0x065f], // Arabic marks
  [0x0670, 0x0670],
  [0x06d6, 0x06dc], // Arabic marks
  [0x06df, 0x06e4],
  [0x06e7, 0x06e8],
  [0x06ea, 0x06ed],
  [0x0711, 0x0711], // Syriac
  [0x0730, 0x074a],
  [0x07a6, 0x07b0], // Thaana
  [0x07eb, 0x07f3],
  [0x0816, 0x0819], // Samaritan / Mandaic
  [0x081b, 0x0823],
  [0x0825, 0x0827],
  [0x0829, 0x082d],
  [0x0859, 0x085b], // Mandaic
  [0x08d3, 0x08e1], // Arabic extended-A
  [0x08e3, 0x0902], // Devanagari spacing + combining
  [0x093a, 0x093a],
  [0x093c, 0x093c],
  [0x0941, 0x0948], // Devanagari vowel signs
  [0x094d, 0x094d],
  [0x0951, 0x0957],
  [0x0962, 0x0963],
  [0x0981, 0x0981], // Bengali
  [0x09bc, 0x09bc],
  [0x09c1, 0x09c4],
  [0x09cd, 0x09cd],
  [0x09e2, 0x09e3],
  [0x0a01, 0x0a02], // Gurmukhi
  [0x0a3c, 0x0a3c],
  [0x0a41, 0x0a42],
  [0x0a47, 0x0a48],
  [0x0a4b, 0x0a4d],
  [0x0a70, 0x0a71],
  [0x0a81, 0x0a82], // Gujarati
  [0x0abc, 0x0abc],
  [0x0ac1, 0x0ac5],
  [0x0ac7, 0x0ac8],
  [0x0acd, 0x0acd],
  [0x0b01, 0x0b01], // Oriya
  [0x0b3c, 0x0b3c],
  [0x0b3f, 0x0b3f],
  [0x0b41, 0x0b44],
  [0x0b4d, 0x0b4d],
  [0x0b56, 0x0b56],
  [0x0b82, 0x0b82], // Tamil
  [0x0bc0, 0x0bc0],
  [0x0bcd, 0x0bcd],
  [0x0c00, 0x0c00], // Telugu
  [0x0c3e, 0x0c40],
  [0x0c46, 0x0c48],
  [0x0c4a, 0x0c4d],
  [0x0cbc, 0x0cbc],
  [0x0ccc, 0x0ccd],
  [0x0d41, 0x0d44], // Malayalam
  [0x0d4d, 0x0d4d],
  [0x0dca, 0x0dca],
  [0x0e31, 0x0e31], // Thai
  [0x0e34, 0x0e3a],
  [0x0e47, 0x0e4e],
  [0x0f71, 0x0f7e], // Tibetan
  [0x0f80, 0x0f84],
  [0x0f86, 0x0f87],
  [0x102d, 0x1030], // Myanmar
  [0x1032, 0x1037],
  [0x1039, 0x103a],
  [0x1058, 0x1059],
  [0x135d, 0x135f], // Ethiopic
  [0x1712, 0x1714],
  [0x17b4, 0x17b5], // Khmer
  [0x17b7, 0x17bd],
  [0x17c6, 0x17c6],
  [0x17c9, 0x17d3],
  [0x180b, 0x180e], // Mongolian / variation
  [0x1a17, 0x1a18], // Buginese
  [0x1ab0, 0x1aff], // Combining Diacritical Marks Extended
  [0x1dc0, 0x1dff], // Combining Diacritical Marks Supplement
  [0x200b, 0x200f], // ZWSP, ZWNJ, ZWJ, LRM, RLM
  [0x2028, 0x202e], // line/paragraph separators + bidi overrides
  [0x2060, 0x2064], // word joiner, invisible operators
  [0x2066, 0x206f], // bidi isolates
  [0x20d0, 0x20f0], // Combining Diacritical Marks for Symbols
  [0xfe00, 0xfe0f], // VARIATION SELECTOR-1..16 (incl. VS16 emoji selector)
  [0xfe20, 0xfe2f], // Combining Half Marks
  [0xfeff, 0xfeff], // ZWNBSP / BOM
  [0xfff9, 0xfffb], // interlinear annotations
  [0x101fd, 0x101fd], // combining marks
  [0x10a01, 0x10a03],
  [0x1d167, 0x1d169], // musical combining
  [0x1d17b, 0x1d182],
  [0x1d185, 0x1d18b],
  [0x1d1aa, 0x1d1ad],
  [0x1d242, 0x1d244],
  [0xe0001, 0xe0001], // language tag
  [0xe0020, 0xe007f], // tag characters
  [0xe0100, 0xe01ef], // variation selectors supplement
];

/**
 * Double width: East Asian Wide + Fullwidth, plus the emoji blocks that render
 * as a pair of cells. The ranges that matter in practice are kana, Hangul, the
 * CJK ideograph planes and the fullwidth forms; the rest close the obvious gaps
 * (bopomofo, yi, CJK compatibility ideographs, the supplementary planes).
 */
const WIDE: readonly Range[] = [
  [0x1100, 0x115f], // Hangul Jamo (initial consonants)
  [0x231a, 0x231b], // watch / hourglass
  [0x2329, 0x232a], // angle brackets
  [0x23e9, 0x23ec], // media controls
  [0x23f0, 0x23f0],
  [0x23f3, 0x23f3],
  [0x25fd, 0x25fe], // small squares
  [0x2614, 0x2615], // umbrella / hot beverage
  [0x2648, 0x2653], // zodiac
  [0x267f, 0x267f],
  [0x2693, 0x2693],
  [0x26a1, 0x26a1],
  [0x26aa, 0x26ab],
  [0x26bd, 0x26be],
  [0x26c4, 0x26c5],
  [0x26ce, 0x26ce],
  [0x26d4, 0x26d4],
  [0x26ea, 0x26ea],
  [0x26f2, 0x26f3],
  [0x26f5, 0x26f5],
  [0x26fa, 0x26fa],
  [0x26fd, 0x26fd],
  [0x2705, 0x2705],
  [0x270a, 0x270b],
  [0x2728, 0x2728],
  [0x274c, 0x274c],
  [0x274e, 0x274e],
  [0x2753, 0x2755],
  [0x2757, 0x2757],
  [0x2795, 0x2797],
  [0x27b0, 0x27b0],
  [0x27bf, 0x27bf],
  [0x2b1b, 0x2b1c],
  [0x2b50, 0x2b50],
  [0x2b55, 0x2b55],
  [0x2e80, 0x2e99], // CJK radicals supplement
  [0x2e9b, 0x2ef3],
  [0x2f00, 0x2fd5], // Kangxi radicals
  [0x2ff0, 0x2ffb], // ideographic description
  [0x3000, 0x303e], // ideographic space + CJK symbols and punctuation
  [0x3041, 0x3096], // hiragana
  [0x3099, 0x30ff], // katakana
  [0x3105, 0x312f], // bopomofo
  [0x3131, 0x318e], // hangul compatibility jamo
  [0x3190, 0x31e3], // kanbun, bopomofo extended, CJK strokes
  [0x31f0, 0x321e], // katakana phonetic extensions, enclosed CJK
  [0x3220, 0x3247], // enclosed CJK letters and months
  [0x3250, 0x4dbf], // enclosed CJK, CJK unified ideographs extension A
  [0x4e00, 0xa48c], // CJK unified ideographs (+ Yi)
  [0xa490, 0xa4c6], // Yi radicals
  [0xa960, 0xa97c], // Hangul Jamo Extended-A
  [0xac00, 0xd7a3], // Hangul syllables
  [0xf900, 0xfaff], // CJK compatibility ideographs
  [0xfe10, 0xfe19], // vertical forms
  [0xfe30, 0xfe6b], // CJK compatibility forms + small form variants
  [0xff01, 0xff60], // fullwidth ASCII variants
  [0xffe0, 0xffe6], // fullwidth signs
  [0x16fe0, 0x16fe4], // Tangut / Nushu marks
  [0x16ff0, 0x16ff1],
  [0x17000, 0x187f7], // Tangut
  [0x18800, 0x18cd5], // Tangut components
  [0x18d00, 0x18d08],
  [0x1aff0, 0x1aff3], // kana extended-B
  [0x1aff5, 0x1affb],
  [0x1affd, 0x1affe],
  [0x1b000, 0x1b122], // kana supplement / extended-A
  [0x1b132, 0x1b132],
  [0x1b150, 0x1b152],
  [0x1b155, 0x1b155],
  [0x1b164, 0x1b167],
  [0x1b170, 0x1b2fb], // Nushu
  [0x1f004, 0x1f004], // mahjong
  [0x1f0cf, 0x1f0cf], // joker
  [0x1f18e, 0x1f18e], // AB button
  [0x1f191, 0x1f19a], // squared latin letters
  [0x1f200, 0x1f320], // enclosed ideographic supplement + emoji
  [0x1f32d, 0x1f335],
  [0x1f337, 0x1f37c],
  [0x1f37e, 0x1f393],
  [0x1f3a0, 0x1f3ca],
  [0x1f3cf, 0x1f3d3],
  [0x1f3e0, 0x1f3f0],
  [0x1f3f4, 0x1f3f4],
  [0x1f3f8, 0x1f43e],
  [0x1f440, 0x1f440],
  [0x1f442, 0x1f4fc],
  [0x1f4ff, 0x1f53d],
  [0x1f54b, 0x1f54e],
  [0x1f550, 0x1f567],
  [0x1f57a, 0x1f57a],
  [0x1f595, 0x1f596],
  [0x1f5a4, 0x1f5a4],
  [0x1f5fb, 0x1f64f], // people / emoji
  [0x1f680, 0x1f6c5], // transport
  [0x1f6cc, 0x1f6cc],
  [0x1f6d0, 0x1f6d2],
  [0x1f6d5, 0x1f6d7],
  [0x1f6eb, 0x1f6ec],
  [0x1f6f4, 0x1f6fc],
  [0x1f7e0, 0x1f7eb],
  [0x1f90c, 0x1f9ff], // supplemental symbols + chess
  [0x1fa70, 0x1faff], // symbols and pictographs extended-A
  [0x20000, 0x2fffd], // CJK unified ideographs extension B..F
  [0x30000, 0x3fffd], // CJK unified ideographs extension G+
];

/** Binary search over a sorted, non-overlapping range table. */
function inRanges(ranges: readonly Range[], cp: number): boolean {
  let lo = 0;
  let hi = ranges.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const [start, end] = ranges[mid];
    if (cp < start) hi = mid - 1;
    else if (cp > end) lo = mid + 1;
    else return true;
  }
  return false;
}

/**
 * Cells a code point occupies in a terminal grid: 0, 1 or 2.
 *
 * Control characters report 1 rather than 0: they never reach the cell buffer
 * (the parser consumes them), and returning 0 for them would make any stray
 * value silently swallow a column.
 */
export function wcwidth(codePoint: number): 0 | 1 | 2 {
  if (!Number.isFinite(codePoint) || codePoint < 0) return 1;
  const cp = Math.floor(codePoint);
  if (cp > 0x10ffff) return 1;
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return 1;
  // Wide is checked first: the WIDE table is the more specific claim, and the
  // two tables do not overlap by construction.
  if (inRanges(WIDE, cp)) return 2;
  if (inRanges(ZERO_WIDTH, cp)) return 0;
  return 1;
}

/** The xterm `IUnicodeVersionProvider` shape, so `register()` accepts this as-is. */
export interface UnicodeWidthProvider {
  readonly version: string;
  wcwidth(codepoint: number): 0 | 1 | 2;
}

export const unicodeWidthProvider: UnicodeWidthProvider = {
  version: UNICODE_WIDTH_VERSION,
  wcwidth,
};

/** The xterm surface `installUnicodeWidth` touches, narrowed so it can be faked. */
interface UnicodeAwareTerminal {
  unicode?: {
    register(provider: UnicodeWidthProvider): void;
    readonly versions: ReadonlyArray<string>;
    activeVersion: string;
  };
}

/**
 * Register the table above with a live xterm and make it the active version.
 *
 * Returns true when the terminal took it. A build without
 * `Terminal.unicode` (or one that rejects the provider) is NOT an error: the
 * pane still works, columns are just measured with xterm's narrower default.
 * Callers must not assume CJK alignment on the strength of this returning true
 * without the app having been run.
 */
export function installUnicodeWidth(term: UnicodeAwareTerminal): boolean {
  const unicode = term?.unicode;
  if (!unicode || typeof unicode.register !== 'function') return false;
  try {
    unicode.register(unicodeWidthProvider);
    if (unicode.versions?.includes(UNICODE_WIDTH_VERSION)) {
      unicode.activeVersion = UNICODE_WIDTH_VERSION;
    }
    return true;
  } catch {
    return false;
  }
}
