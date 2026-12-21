import { describe, expect, it } from 'vitest';
import { containedImagePath } from '../../../packages/markdown/MarkdownRenderer';
import { classifyImageSource } from '../../../packages/markdown/imageSource';

describe('containedImagePath', () => {
  const base = 'C:/work/sample-project';

  it('joins a relative path against the checkout', () => {
    expect(containedImagePath('assets/shot.png', base)).toBe('C:/work/sample-project/assets/shot.png');
    expect(containedImagePath('./assets/shot.png', base)).toBe('C:/work/sample-project/assets/shot.png');
  });

  it('normalises an absolute path inside the checkout', () => {
    expect(containedImagePath('C:\\work\\sample-project\\a\\..\\b.png', base)).toBe(
      'C:/work/sample-project/b.png',
    );
  });

  it('refuses to escape the checkout with dot segments', () => {
    expect(containedImagePath('../secrets.png', base)).toBeNull();
    expect(containedImagePath('C:/work/other/secret.png', base)).toBeNull();
  });

  it('accepts a file URL that stays inside the checkout', () => {
    expect(containedImagePath('file:///C:/work/sample-project/shot.png', base)).toBe(
      'C:/work/sample-project/shot.png',
    );
  });

  it('leaves network and data URLs to the classifier', () => {
    expect(containedImagePath('https://example.com/a.png', base)).toBeNull();
    expect(containedImagePath('data:image/png;base64,aaa', base)).toBeNull();
  });

  it('does nothing without a base directory', () => {
    expect(containedImagePath('assets/shot.png', null)).toBeNull();
  });
});

describe('classifyImageSource', () => {
  const base = 'C:/work/sample-project';

  it('classifies a contained raster path for bounded backend preview', () => {
    expect(classifyImageSource('.haru/attachments/shot.png', base)).toEqual({
      kind: 'local',
      path: 'C:/work/sample-project/.haru/attachments/shot.png',
    });
  });

  it('accepts a legitimate absolute Windows path inside the project', () => {
    expect(classifyImageSource('C:\\work\\sample-project\\assets\\shot.png', base)).toEqual({
      kind: 'local',
      path: 'C:/work/sample-project/assets/shot.png',
    });
    expect(classifyImageSource('C:/work/sample-project/assets/shot.png', base)).toEqual({
      kind: 'local',
      path: 'C:/work/sample-project/assets/shot.png',
    });
  });

  it('rejects drive-relative Windows paths instead of treating the drive as a scheme', () => {
    expect(classifyImageSource('C:assets\\shot.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Image path is incomplete',
    });
  });

  it('refuses paths outside the project before any preview request', () => {
    expect(classifyImageSource('../outside.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Image outside this project',
    });
  });

  it('explains how to attach the user’s exact outside-project Pictures example', () => {
    const result = classifyImageSource('C:\\Users\\example\\Pictures\\shot.png', base);
    expect(result).toMatchObject({
      kind: 'unsupported',
      title: 'Image outside this project',
    });
    expect(result.reason).toContain('Attach files');
    expect(result.reason).toContain('.haru/attachments');
  });

  it('rejects UNC paths and hosted file URLs unless the workspace itself is UNC', () => {
    expect(classifyImageSource('\\\\server\\share\\shot.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Network image path blocked',
    });
    expect(classifyImageSource('file://server/share/shot.png', base)).toMatchObject({
      kind: 'unsupported',
      title: 'Network image path blocked',
    });

    const uncBase = '\\\\server\\share\\project';
    expect(classifyImageSource('\\\\server\\share\\project\\shot.png', uncBase)).toEqual({
      kind: 'local',
      path: '\\\\server\\share\\project\\shot.png',
    });
    expect(classifyImageSource('file://server/share/project/shot.png', uncBase)).toEqual({
      kind: 'local',
      path: '\\\\server\\share\\project\\shot.png',
    });
  });

  it('allows only bounded raster data URLs', () => {
    expect(classifyImageSource('data:image/png;base64,AAAA', base).kind).toBe('inline');
    expect(classifyImageSource('data:image/svg+xml;base64,AAAA', base).kind).toBe('unsupported');
    expect(
      classifyImageSource(`data:image/png;base64,${'A'.repeat(2_800_001)}`, base).kind,
    ).toBe('unsupported');
  });

  it('does not auto-load a remote image', () => {
    expect(classifyImageSource('https://example.com/shot.png', base)).toMatchObject({
      kind: 'external',
      externalUrl: 'https://example.com/shot.png',
    });
    expect(classifyImageSource('http://localhost:1420/shot.png', base).kind).toBe('external');
  });

  it('refuses SVG and executable local formats', () => {
    expect(classifyImageSource('assets/diagram.svg', base).kind).toBe('unsupported');
    expect(classifyImageSource('assets/page.html', base).kind).toBe('unsupported');
  });
});
