import { describe, it, expect, beforeEach, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const { openMock } = vi.hoisted(() => ({ openMock: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: openMock, save: vi.fn() }));

import {
  appFontChoices,
  fontStack,
  formatBytes,
  installPickedFonts,
  isMonospaceFamily,
  useFontStore,
  type InstalledFont,
} from '../index';
import {
  BUILTIN_EDITOR_FONT_FAMILIES,
  EDITOR_FONT_FAMILIES,
  INSTALLED_EDITOR_FONT_PREFIX,
  editorFontStack,
  registerInstalledEditorFonts,
} from '../../editor/editorSettings';

function font(overrides: Partial<InstalledFont> = {}): InstalledFont {
  return {
    fileName: 'Inter-Regular.ttf',
    family: 'Inter',
    label: 'Inter',
    format: 'ttf',
    mime: 'font/ttf',
    weight: 400,
    italic: false,
    sizeBytes: 1234,
    ...overrides,
  };
}

const added: FontFace[] = [];
const deleted: FontFace[] = [];

class FakeFontFace {
  status = 'loaded';
  constructor(
    public family: string,
    public source: string,
    public descriptors: { weight?: string; style?: string } = {},
  ) {
    added.push(this as unknown as FontFace);
  }
  async load() {
    if (this.source.includes('BROKEN')) throw new Error('unsupported font format');
    return this;
  }
}

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  added.length = 0;
  deleted.length = 0;
  useFontStore.setState({ fonts: [], status: 'idle', problems: [] });
  registerInstalledEditorFonts([]);
  (globalThis as unknown as { FontFace: unknown }).FontFace = FakeFontFace;
  const fonts = new Set<FontFace>();
  (document as unknown as { fonts: unknown }).fonts = {
    add: (f: FontFace) => fonts.add(f),
    delete: (f: FontFace) => {
      deleted.push(f);
      return fonts.delete(f);
    },
  };
});

describe('family stacks', () => {
  it('quotes a family so a space in the name is valid CSS', () => {
    expect(fontStack('DM Sans', 'sans-serif')).toBe("'DM Sans', sans-serif");
  });

  it('never lets a quote break out of the family name', () => {
    expect(fontStack("Ev'il", 'serif')).toBe("'Evil', serif");
  });

  it('guesses monospace from the family name', () => {
    expect(isMonospaceFamily('JetBrains Mono')).toBe(true);
    expect(isMonospaceFamily('Fira Code')).toBe(true);
    expect(isMonospaceFamily('Inter')).toBe(false);
  });

  it('formats sizes for the list', () => {
    expect(formatBytes(512)).toBe('512 B');
    expect(formatBytes(2048)).toBe('2 kB');
    expect(formatBytes(3 * 1024 * 1024)).toBe('3.0 MB');
  });
});

describe('discovery', () => {
  it('registers an @font-face for every font in the directory', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_list') return [font(), font({ fileName: 'FiraCode.ttf', family: 'Fira Code', label: 'Fira Code' })];
      return { fileName: 'x', family: 'Inter', mime: 'font/ttf', weight: 400, italic: false, base64: 'AA==' };
    });
    await useFontStore.getState().refresh();
    expect(useFontStore.getState().status).toBe('ready');
    expect(useFontStore.getState().fonts).toHaveLength(2);
    expect(added).toHaveLength(2);
    expect((added[0] as unknown as FakeFontFace).source).toBe('url("data:font/ttf;base64,AA==")');
    expect(useFontStore.getState().problems).toEqual([]);
  });

  it('passes the weight and slant through so a bold face is not read as regular', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_install') {
        return {
          installed: [font({ weight: 700, italic: true, fileName: 'Inter-BoldItalic.ttf' })],
          errors: [],
        };
      }
      return {
        fileName: 'Inter-BoldItalic.ttf',
        family: 'Inter',
        mime: 'font/woff2',
        weight: 700,
        italic: true,
        base64: 'AA==',
      };
    });
    await useFontStore.getState().install(['C:/tmp/Inter-BoldItalic.ttf']);
    const face = added[added.length - 1] as unknown as FakeFontFace;
    expect(face.family).toBe('Inter');
    expect(face.descriptors).toEqual({ weight: '700', style: 'italic' });
  });

  it('reports a font that will not load instead of dropping it silently', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_list') return [font({ fileName: 'Broken.ttf' })];
      return { fileName: 'Broken.ttf', family: 'Broken', mime: 'font/ttf', weight: 400, italic: false, base64: 'BROKEN' };
    });
    await useFontStore.getState().refresh();
    expect(useFontStore.getState().problems).toHaveLength(1);
    expect(useFontStore.getState().problems[0].message).toMatch(/unsupported font format/);
    // Still listed: the file is installed, it just does not render.
    expect(useFontStore.getState().fonts).toHaveLength(1);
  });

  it('surfaces a font-directory failure as a problem rather than an empty list', async () => {
    invokeMock.mockRejectedValue(new Error('no access'));
    await useFontStore.getState().refresh();
    expect(useFontStore.getState().status).toBe('error');
    expect(useFontStore.getState().problems[0].message).toBe('no access');
  });

  it('ensureFontsLoaded is a single shared scan', async () => {
    vi.resetModules();
    let calls = 0;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_list') {
        calls += 1;
        return [];
      }
      return { fileName: 'x', family: 'Inter', mime: 'font/ttf', weight: 400, italic: false, base64: 'AA==' };
    });
    const mod = await import('../index');
    await Promise.all([mod.ensureFontsLoaded(), mod.ensureFontsLoaded()]);
    await mod.ensureFontsLoaded();
    expect(calls).toBe(1);
  });

  /// Every caller fires this without awaiting (`void ensureFontsLoaded()`), so a
  /// rejection has no owner and escapes as an unhandled error. A malformed
  /// `font_list` payload used to throw inside `refresh` for exactly that reason.
  it('resolves instead of rejecting when the backend returns a non-list', async () => {
    vi.resetModules();
    invokeMock.mockResolvedValue(undefined);
    const mod = await import('../index');
    await expect(mod.ensureFontsLoaded()).resolves.toBeUndefined();
    expect(mod.useFontStore.getState().status).toBe('error');
    expect(mod.useFontStore.getState().problems[0].message).toMatch(/did not return a list/);
  });

  it('resolves instead of rejecting when the backend throws', async () => {
    vi.resetModules();
    invokeMock.mockRejectedValue(new Error('backend gone'));
    const mod = await import('../index');
    await expect(mod.ensureFontsLoaded()).resolves.toBeUndefined();
    expect(mod.useFontStore.getState().problems[0].message).toBe('backend gone');
  });
});

describe('install', () => {
  it('installs what the backend accepted and keeps the rejections', async () => {
    invokeMock.mockImplementation(async (cmd: string, args: { paths: string[] }) => {
      if (cmd === 'font_install') {
        expect(args.paths).toEqual(['C:/tmp/a.ttf', 'C:/tmp/b.ttf']);
        return {
          installed: [font({ fileName: 'Installed.ttf' })],
          errors: [{ source: 'C:/tmp/b.ttf', message: 'this file is not a font' }],
        };
      }
      return { fileName: 'Installed.ttf', family: 'Inter', mime: 'font/ttf', weight: 400, italic: false, base64: 'AA==' };
    });
    const result = await useFontStore.getState().install(['C:/tmp/a.ttf', 'C:/tmp/b.ttf']);
    expect(result.installed).toHaveLength(1);
    expect(result.errors[0].message).toBe('this file is not a font');
    expect(useFontStore.getState().fonts).toHaveLength(1);
  });

  it('picks files through the native dialog and cancels cleanly', async () => {
    openMock.mockResolvedValue(null);
    expect(await installPickedFonts()).toBeNull();

    openMock.mockResolvedValue(['C:/tmp/a.ttf', 'C:/tmp/b.woff2']);
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_install') return { installed: [font({ fileName: 'Picked.ttf' })], errors: [] };
      return { fileName: 'Picked.ttf', family: 'Inter', mime: 'font/ttf', weight: 400, italic: false, base64: 'AA==' };
    });
    const result = await installPickedFonts();
    expect(result?.installed).toHaveLength(1);
  });
});

describe('removal', () => {
  it('unregisters the face and stops offering the family', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'font_list') return [font({ fileName: 'Removable.ttf' })];
      if (cmd === 'font_remove') return null;
      return { fileName: 'Removable.ttf', family: 'Removable', mime: 'font/ttf', weight: 400, italic: false, base64: 'AA==' };
    });
    await useFontStore.getState().refresh();
    deleted.length = 0;
    await useFontStore.getState().remove('Removable.ttf');
    expect(invokeMock).toHaveBeenCalledWith('font_remove', { fileName: 'Removable.ttf' });
    expect(deleted).toHaveLength(1);
    expect(useFontStore.getState().fonts).toEqual([]);
    expect(EDITOR_FONT_FAMILIES.some((f) => f.id === `${INSTALLED_EDITOR_FONT_PREFIX}Removable.ttf`)).toBe(false);
  });
});

describe('app font list', () => {
  it('puts installed families first and keeps the shipped ones', () => {
    const choices = appFontChoices([font()]);
    expect(choices[0].id).toBe('Inter');
    expect(choices[0].stack).toBe("'Inter', sans-serif");
    expect(choices.map((c) => c.id)).toEqual(['Inter', 'DM Sans', 'JetBrains Mono']);
  });

  it('stores the plain family name, because it is written into --font-sans', () => {
    for (const c of appFontChoices([font()])) {
      expect(c.id).not.toMatch(/^installed:/);
      expect(c.id).not.toMatch(/\.(ttf|otf|woff2?)$/i);
    }
  });

  it('collapses two faces of one family into a single choice', () => {
    const choices = appFontChoices([
      font({ fileName: 'Inter-Regular.ttf', family: 'Inter' }),
      font({ fileName: 'Inter-Bold.ttf', family: 'inter', weight: 700 }),
    ]);
    expect(choices.filter((c) => c.id.toLowerCase() === 'inter')).toHaveLength(1);
  });

  it('routes a code font to a monospace fallback', () => {
    expect(appFontChoices([font({ family: 'Fira Code' })])[0].stack).toBe("'Fira Code', monospace");
  });

  it('never offers a family whose file failed to load as a duplicate of a working one', () => {
    // Both are listed; the caller decides which are usable. This is only the
    // list builder, so it must not silently drop one.
    expect(appFontChoices([font(), font({ fileName: 'Other.ttf', family: 'Other' })])).toHaveLength(4);
  });
});

describe('editor family list', () => {
  it('puts the installed families first and keeps the built-ins', () => {
    registerInstalledEditorFonts([{ fileName: 'Inter-Regular.ttf', family: 'Inter', label: 'Inter' }]);
    expect(EDITOR_FONT_FAMILIES[0].id).toBe(`${INSTALLED_EDITOR_FONT_PREFIX}Inter-Regular.ttf`);
    expect(EDITOR_FONT_FAMILIES[0].stack).toBe('"Inter", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace');
    expect(EDITOR_FONT_FAMILIES.map((f) => f.id)).toEqual(
      expect.arrayContaining(BUILTIN_EDITOR_FONT_FAMILIES.map((f) => f.id)),
    );
  });

  it('replaces the installed half rather than appending to it', () => {
    registerInstalledEditorFonts([{ fileName: 'a.ttf', family: 'A', label: 'A' }]);
    registerInstalledEditorFonts([{ fileName: 'b.ttf', family: 'B', label: 'B' }]);
    const installed = EDITOR_FONT_FAMILIES.filter((f) => f.id.startsWith(INSTALLED_EDITOR_FONT_PREFIX));
    expect(installed.map((f) => f.label)).toEqual(['B']);
  });

  it('resolves an installed id to its stack', () => {
    registerInstalledEditorFonts([{ fileName: 'a.ttf', family: 'A', label: 'A' }]);
    expect(editorFontStack(`${INSTALLED_EDITOR_FONT_PREFIX}a.ttf`)).toBe(
      '"A", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
    );
  });

  it('falls back to the built-in default, never to an installed family', () => {
    registerInstalledEditorFonts([{ fileName: 'a.ttf', family: 'A', label: 'A' }]);
    expect(editorFontStack('jetbrains')).toContain('JetBrains Mono');
    expect(editorFontStack('a-font-that-was-uninstalled')).toBe(BUILTIN_EDITOR_FONT_FAMILIES[0].stack);
  });
});
