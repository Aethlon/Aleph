import { describe, it, expect, beforeEach, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));

import { useStore } from '../../../store';
import { clearCustomTheme, CUSTOM_THEME_DEFAULTS } from '../themes';
import { blankCustomTheme, customThemeFromBuiltin, resolveCustomTheme } from '../schema';
import {
  activeDocumentFor,
  adoptLegacyCustomThemes,
  applyCustomThemeToStore,
  customThemeDocumentsForMode,
  customThemeSlotId,
  syncCustomThemeAppearance,
  useCustomThemeLibrary,
} from '../library';

function resetLibrary() {
  useCustomThemeLibrary.setState({ documents: [], active: { dark: null, light: null } });
}

function library() {
  return useCustomThemeLibrary.getState();
}

beforeEach(() => {
  resetLibrary();
  clearCustomTheme();
  useStore.setState({
    darkThemeId: 'dark',
    lightThemeId: 'light',
    customDarkTheme: null,
    customLightTheme: null,
    themeMode: 'dark',
  } as never);
});

describe('the library is the source of documents, the store drives the DOM', () => {
  it('saves a document and makes it the active one for its mode', () => {
    const document = blankCustomTheme('dark', 'Mine');
    library().saveDocument(document);
    expect(library().documents).toHaveLength(1);
    expect(library().active.dark).toBe(document.id);
    expect(activeDocumentFor(library(), 'dark')?.name).toBe('Mine');
    expect(activeDocumentFor(library(), 'light')).toBeNull();
  });

  it('upserts by id, so editing never duplicates a theme', () => {
    const document = blankCustomTheme('dark', 'Mine');
    library().saveDocument(document);
    library().saveDocument({ ...document, tokens: { ...document.tokens, accent: '#ff0000' } });
    expect(library().documents).toHaveLength(1);
    expect(library().documents[0].tokens.accent).toBe('#ff0000');
  });

  it('survives a rename because the id is the key, not the name', () => {
    const document = blankCustomTheme('dark', 'Mine');
    library().saveDocument(document);
    library().saveDocument({ ...document, name: 'Renamed' });
    expect(library().documents).toHaveLength(1);
    expect(library().active.dark).toBe(document.id);
    expect(library().documents[0].name).toBe('Renamed');
  });

  it('does not switch the app to a theme that is not on screen', () => {
    library().saveDocument(blankCustomTheme('dark', 'Mine'));
    expect(useStore.getState().darkThemeId).toBe('dark');
    expect(useStore.getState().customDarkTheme).toBeNull();
  });

  it('re-applies through the store when the custom slot is already live', () => {
    library().saveDocument(blankCustomTheme('dark', 'Mine'));
    library().setActive('dark', library().active.dark);
    const document = activeDocumentFor(library(), 'dark');
    if (!document) throw new Error('no active document');
    library().saveDocument({ ...document, tokens: { ...document.tokens, accent: '#ff0000' } });
    expect(useStore.getState().darkThemeId).toBe(customThemeSlotId('dark'));
    expect(useStore.getState().customDarkTheme?.accent).toBe('#ff0000');
  });
});

describe('activation', () => {
  it('writes the resolved token map and takes the slot', () => {
    const nord = customThemeFromBuiltin('nord');
    library().saveDocument(nord);
    library().setActive('dark', nord.id);
    expect(useStore.getState().darkThemeId).toBe('custom-dark');
    expect(useStore.getState().customDarkTheme).toEqual(resolveCustomTheme(nord));
    expect(document.documentElement.className).toContain('theme-custom-dark');

  });

  it('leaving the slot returns the mode to a built-in theme and drops the map', () => {
    const mine = blankCustomTheme('light', 'Mine');
    library().saveDocument(mine);
    library().setActive('light', mine.id);
    library().setActive('light', null);
    expect(useStore.getState().lightThemeId).toBe('light');
    expect(useStore.getState().customLightTheme).toBeNull();
  });

  it('removing a live theme does not strand the app on a custom slot', () => {
    const mine = blankCustomTheme('dark', 'Mine');
    library().saveDocument(mine);
    library().setActive('dark', mine.id);
    library().removeDocument(mine.id);
    expect(library().documents).toHaveLength(0);
    expect(library().active.dark).toBeNull();
    expect(useStore.getState().darkThemeId).toBe('dark');
    expect(useStore.getState().customDarkTheme).toBeNull();
  });

  it('ignores an unknown id instead of clearing anything', () => {
    const mine = blankCustomTheme('dark', 'Mine');
    library().saveDocument(mine);
    library().setActive('dark', mine.id);
    library().setActive('dark', 'nope');
    expect(useStore.getState().darkThemeId).toBe('custom-dark');
  });
});


describe('applyCustomThemeToStore', () => {
  it('lays the contrast overlay back over the store re-apply', () => {
    const highContrast = blankCustomTheme('dark', 'High contrast');
    highContrast.appearance = 'contrast';
    applyCustomThemeToStore(highContrast);
    expect(document.documentElement.style.getPropertyValue('--overlay-pressed')).not.toBe('');
    expect(useStore.getState().customDarkTheme).toEqual(resolveCustomTheme(highContrast));
  });
});

describe('syncCustomThemeAppearance', () => {
  it('re-applies a contrast theme that booted as base', () => {
    const highContrast = blankCustomTheme('dark', 'High contrast');
    highContrast.appearance = 'contrast';
    library().saveDocument(highContrast);
    library().setActive('dark', highContrast.id);

    // Simulate the boot path: main.tsx applies the persisted map with two args.
    clearCustomTheme();
    useStore.setState({ darkThemeId: 'custom-dark' } as never);
    syncCustomThemeAppearance();
    expect(document.documentElement.style.getPropertyValue('--overlay-pressed')).not.toBe('');
  });

  it('does nothing for a built-in theme', () => {
    useStore.setState({ darkThemeId: 'nord' } as never);
    clearCustomTheme();
    syncCustomThemeAppearance();
    expect(document.documentElement.className).not.toContain('theme-custom');
  });
});

describe('adoptLegacyCustomThemes', () => {
  it('turns a pre-library custom theme into an editable document', () => {
    useStore.setState({
      darkThemeId: 'custom-dark',
      customDarkTheme: { accent: '#ff0000' },
    } as never);
    adoptLegacyCustomThemes();
    expect(library().documents).toHaveLength(1);
    const adopted = library().documents[0];
    expect(adopted.mode).toBe('dark');
    expect(adopted.tokens.accent).toBe('#ff0000');
    for (const key of Object.keys(CUSTOM_THEME_DEFAULTS.dark)) {
      expect(adopted.tokens[key], key).toBeTruthy();
    }
  });

  it('never overwrites a document that already exists', () => {
    const document = blankCustomTheme('dark', 'Mine');
    library().saveDocument(document);
    useStore.setState({ darkThemeId: 'custom-dark', customDarkTheme: { accent: '#ff0000' } } as never);
    adoptLegacyCustomThemes();
    expect(library().documents).toHaveLength(1);
    expect(library().documents[0].name).toBe('Mine');
  });

  it('ignores a built-in theme with no custom map', () => {
    useStore.setState({ darkThemeId: 'nord' } as never);
    adoptLegacyCustomThemes();
    expect(library().documents).toHaveLength(0);
  });
});

describe('customThemeDocumentsForMode', () => {
  it('keeps the two modes apart', () => {
    library().saveDocument(blankCustomTheme('dark', 'D'));
    library().saveDocument(blankCustomTheme('light', 'L'));
    expect(customThemeDocumentsForMode(library(), 'dark').map((d) => d.name)).toEqual(['D']);
    expect(customThemeDocumentsForMode(library(), 'light').map((d) => d.name)).toEqual(['L']);
  });
});
