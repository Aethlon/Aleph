/**
 * Where the blame readout is allowed to live.
 *
 * This was a real bug, twice. The blame card was positioned 42px above the
 * caret, then moved to the bottom-left of the editor host - and both positions
 * covered the code being read, because *any* overlay inside the monaco host
 * paints over the text. The user reported it as an annoying floating widget
 * before the first fix and again after the second.
 *
 * The fix is structural rather than positional: the readout moved into the
 * editor's chrome row, where it cannot overlap anything. A positional fix would
 * have regressed the next time the row moved, so this pins the structure.
 *
 * Source-level assertions, matching the existing style in editorTab.test.tsx:
 * the behaviour depends on monaco cursor simulation and live blame fetches,
 * which jsdom cannot drive, but the invariant worth protecting - "the readout is
 * chrome, not an overlay" - is a fact about these two files.
 */
import { describe, it, expect } from 'vitest';

import editorSrc from '../MonacoEditor.tsx?raw';
import blameCss from '../blame-gutter.css?raw';

describe('blame readout placement', () => {
  it('renders the readout in the chrome row, not as an overlay', () => {
    expect(editorSrc).toContain('data-testid="haru-blame-chip"');
    // It sits in the chrome row next to the line count, which is what makes it
    // chrome instead of an overlay.
    expect(editorSrc).toMatch(/lineCount[\s\S]{0,4000}haru-blame-chip/);
  });

  it('has no caret-tracking or corner-anchored positioning left', () => {
    // The function that produced `vis.top - 42` is gone, and with it every
    // recompute it forced on cursor-move, reveal and fonts:ready.
    expect(editorSrc).not.toContain('computeHudPos');
    expect(editorSrc).not.toContain('hudPos');
    // No absolute-positioned card left to drift over the text.
    expect(blameCss).not.toMatch(/\.haru-blame-hud\s*\{/);
  });

  it('keeps the age dot, which the gutter glyph and the chip share', () => {
    expect(editorSrc).toContain('haru-blame-hud-dot');
    // The colour scale is the single definition of "how old is this", so it has
    // to keep living in the stylesheet rather than moving inline.
    expect(blameCss).toContain('.haru-blame-hud-dot');
    expect(blameCss).toContain('.haru-blage-age-fresh'.replace('blage', 'blame'));
  });

  it('is actionable: the chip opens the Git panel', () => {
    // It was `pointer-events: none` as an overlay, which made it obstruction
    // with no upside. As chrome it has to do something when clicked.
    expect(editorSrc).toContain("data-testid=\"haru-blame-chip\"");
    expect(editorSrc).toContain('onClick={() => openBlameCommit()}');
    expect(blameCss).not.toContain('pointer-events: none');
  });

  it('does not re-advertise authorship through a second floating surface', () => {
    // The glyph-margin markdown hover duplicated both the card and the gutter
    // dot; three overlapping affordances for one fact is the original complaint.
    expect(editorSrc).not.toContain('blameHoverMessage');
    // The blame glyph itself must not carry a hover message either. The one
    // remaining `glyphMarginHoverMessage` in the file is the breakpoint's, which
    // is a different fact with no other surface showing it - so the assertion is
    // scoped to the decoration that owns the blame glyph.
    //
    // Comments are stripped first: the code carries a comment explaining why
    // this hover was removed, and that comment necessarily names the thing
    // being asserted absent.
    const code = editorSrc.replace(/\/\/[^\n]*/g, '');
    const blameGlyph = code.match(/glyphMarginClassName: `haru-blame-glyph[\s\S]{0,400}/)?.[0] ?? '';
    expect(blameGlyph).toContain('haru-blame-glyph');
    expect(blameGlyph).not.toContain('HoverMessage');
  });
});