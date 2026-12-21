import { describe, expect, it } from 'vitest';
import { classifyImageSource, containedImagePath, isInside, MAX_INLINE_IMAGE_CHARS } from '../imageSource';

const base = 'C:/work/sample-project';

describe('image source policy', () => {
  it('keeps a contained local raster on the bounded preview path', () => {
    expect(classifyImageSource('assets/shot.png', base)).toEqual({
      kind: 'local',
      path: 'C:/work/sample-project/assets/shot.png',
    });
  });

  it('never resolves a path outside the checkout', () => {
    expect(containedImagePath('../secret.png', base)).toBeNull();
    expect(classifyImageSource('../secret.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Image outside this project',
    });
  });

  it('does not auto-load remote images', () => {
    expect(classifyImageSource('https://example.com/a.png', base)).toMatchObject({
      kind: 'external',
      externalUrl: 'https://example.com/a.png',
    });
  });

  it('accepts bounded raster data URLs and refuses SVG', () => {
    expect(classifyImageSource('data:image/png;base64,AAAA', base).kind).toBe('inline');
    expect(classifyImageSource('data:image/svg+xml;base64,AAAA', base).kind).toBe('unsupported');
  });

  it('caps the inline raster payload', () => {
    const prefix = 'data:image/png;base64,';
    const atCap = prefix + 'A'.repeat(MAX_INLINE_IMAGE_CHARS - prefix.length);
    expect(classifyImageSource(atCap, base).kind).toBe('inline');
    const overCap = prefix + 'A'.repeat(MAX_INLINE_IMAGE_CHARS);
    expect(classifyImageSource(overCap, base)).toMatchObject({
      kind: 'unsupported',
      title: 'Image not shown',
    });
  });

  it('refuses hostile schemes before any request', () => {
    for (const src of ['javascript:alert(1)', 'vbscript:x', 'asset://localhost/x.png']) {
      expect(classifyImageSource(src, base).kind).toBe('unsupported');
    }
  });

  it('handles Windows drive-relative and UNC ambiguity', () => {
    expect(classifyImageSource('C:assets\\x.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Image path is incomplete',
    });
    expect(classifyImageSource('\\\\server\\share\\x.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Network image path blocked',
    });
  });

  it('compares containment case-insensitively on one separator', () => {
    expect(isInside('C:\\Work\\Project', 'c:/work/project/a.png')).toBe(true);
    expect(isInside('C:\\Work\\Project', 'C:/Work/Project-other/a.png')).toBe(false);
  });
});
