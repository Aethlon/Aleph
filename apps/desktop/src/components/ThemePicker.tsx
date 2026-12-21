// Ctrl+K+T theme picker - command-palette style overlay showing every
// built-in theme plus custom documents, with a search input, swatch previews,
// and live theme preview on hover. Click confirms, Escape reverts.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from './PhosphorIcon';
import {
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick01Icon,
  PencilSimpleIcon as PencilEdit02Icon,
} from '@phosphor-icons/react';
import { useStore } from '../store';
import { ScrollArea } from './ui/scroll-area';
import { THEMES, isDarkTheme, applyCustomTheme } from '../lib/theme/themes';
import { applyThemeMode } from '../packages/ui/themes/mode';
import { ensureFontsLoaded } from '../lib/fonts';
import { syncCustomThemeAppearance, useCustomThemeLibrary } from '../lib/theme/library';
import { requestSettingsTab } from './settings/settingsNav';
import { customThemeFromBuiltin, resolveCustomTheme } from '../lib/theme/schema';
import { transitions } from '../packages/motion';
import { ThemeSwatches } from '../packages/ui/patterns/ThemeSwatches';

// A font the user installed has to be registered before anything asks for it by
// family, and this module is in the graph between `main.tsx` and the first
// render (AppShell imports it statically), so it is the earliest hook this
// feature owns. `ensureFontsLoaded` is idempotent, so the Appearance tab asking
// again costs nothing.
void ensureFontsLoaded();
syncCustomThemeAppearance();

interface Props {
  open: boolean;
  onClose: () => void;
}

/**
 * Hover preview must go through the same DOM mutation the store uses, minus
 * the persisted state. Writing `el.className` directly (as this did) dropped
 * the boot-time `no-theme-transition` class on the first hover, so every later
 * theme switch animated all 18 `:root` custom properties.
 */
function previewClassOn(id: string) {
  const el = document.documentElement;
  const kept = Array.from(el.classList).filter((c) => !/^theme-/.test(c));
  el.className = [...kept, `theme-${id}`].join(' ');
  el.style.colorScheme = isDarkTheme(id) ? 'dark' : 'light';
  // Keep the mode attribute in step with the preview: grouped light-only
  // rules and the shadcn dark variant read it, and a stale value during hover
  // would style the preview as the previous theme.
  applyThemeMode(isDarkTheme(id) ? 'dark' : 'light', el);
}

interface PickerEntry {
  key: string;
  label: string;
  mode: 'dark' | 'light';
  swatch: string[];
  /** A built-in theme id, or null for a document from the custom theme library. */
  builtinId: string | null;
  customId: string | null;
}

export default function ThemePicker({ open, onClose }: Props) {
  const [query, setQuery] = useState('');
  const [hovered, setHovered] = useState<string | null>(null);
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const gridRef = useRef<HTMLDivElement>(null);

  const theme = useStore((s) => s.theme);
  const darkThemeId = useStore((s) => s.darkThemeId);
  const lightThemeId = useStore((s) => s.lightThemeId);
  const applyEffectiveTheme = useStore((s) => s.applyEffectiveTheme);
  const setTheme = useStore((s) => s.setTheme);
  const documents = useCustomThemeLibrary((s) => s.documents);
  const saveDocument = useCustomThemeLibrary((s) => s.saveDocument);
  const setActive = useCustomThemeLibrary((s) => s.setActive);

  // Resolving a document id to its mode needs the document itself, and the
  // library is the only place that knows it - the picker's entries carry the
  // id, not the mode.
  const setActiveFromLibrary = useCallback(
    (id: string) => {
      const doc = useCustomThemeLibrary.getState().documents.find((d) => d.id === id);
      if (doc) setActive(doc.mode, doc.id);
    },
    [setActive],
  );

  // The gallery is the built-in themes plus every custom document, so a theme
  // the user authored is one keystroke away from a built-in one.
  const entries = useMemo<PickerEntry[]>(
    () => [
      ...THEMES.map((t) => ({
        key: t.id,
        label: t.label,
        mode: t.mode,
        swatch: t.c.slice(0, 5),
        builtinId: t.id,
        customId: null,
      })),
      ...documents.map((d) => {
        const tokens = resolveCustomTheme(d);
        return {
          key: d.id,
          label: d.name,
          mode: d.mode,
          swatch: [tokens.accent, tokens.bgDeep, tokens.bgBase, tokens.bgSurface],
          builtinId: null,
          customId: d.id,
        };
      }),
    ],
    [documents],
  );

  const filtered = useMemo(() => {
    if (!query) return entries;
    const q = query.toLowerCase();
    return entries.filter(
      (t) => t.label.toLowerCase().includes(q) || t.key.includes(q) || t.mode.includes(q),
    );
  }, [query, entries]);

  const activeKey = useMemo(() => {
    if (theme === 'custom-dark' || theme === 'custom-light') {
      const slot = theme === 'custom-dark' ? darkThemeId : lightThemeId;
      if (slot !== theme) return null;
      const mode = theme === 'custom-dark' ? 'dark' : 'light';
      return useCustomThemeLibrary.getState().active[mode] ?? null;
    }
    return theme;
  }, [theme, darkThemeId, lightThemeId]);

  // Focus input on open
  useEffect(() => {
    if (open) {
      setQuery('');
      setHovered(null);
      setActiveIdx(0);
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [open]);

  // Preview on hover - apply temporarily, revert on leave
  const previewTheme = useCallback(
    (entry: PickerEntry) => {
      if (entry.key === activeKey) return;
      setHovered(entry.key);
      if (entry.builtinId) {
        previewClassOn(entry.builtinId);
        return;
      }
      const doc = useCustomThemeLibrary.getState().documents.find((d) => d.id === entry.customId);
      if (doc) {
        applyCustomTheme(resolveCustomTheme(doc), doc.mode, doc.appearance);
        document.documentElement.style.colorScheme = doc.mode;
        applyThemeMode(doc.mode);
      }
    },
    [activeKey],
  );

  const revertPreview = useCallback(() => {
    setHovered(null);
    applyEffectiveTheme();
    // applyEffectiveTheme() (store/uiStore.ts) assigns className wholesale,
    // which drops the boot-time no-theme-transition class. Re-assert it here
    // so the preview round-trip does not re-enable the 18 :root transitions.
    document.documentElement.classList.add('no-theme-transition');
  }, [applyEffectiveTheme]);

  const confirmTheme = useCallback(
    (entry: PickerEntry) => {
      if (entry.builtinId) setTheme(entry.builtinId);
      else if (entry.customId) setActiveFromLibrary(entry.customId);
      setHovered(null);
      onClose();
    },
    [setTheme, setActiveFromLibrary, onClose],
  );

  // Keyboard navigation
  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (hovered) revertPreview();
        onClose();
        return;
      }
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setActiveIdx((i) => Math.min(i + 1, filtered.length - 1));
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setActiveIdx((i) => Math.max(i - 1, 0));
      } else if (e.key === 'Enter' && filtered[activeIdx]) {
        e.preventDefault();
        confirmTheme(filtered[activeIdx]);
      }
    },
    [hovered, revertPreview, onClose, filtered, activeIdx, confirmTheme],
  );

  /**
   * The gallery's entry point into the editor: a built-in theme is copied into
   * the library (every colour it sets comes with it) and Settings opens on the
   * custom theme panel. A custom document just selects itself.
   */
  const forkHighlighted = useCallback(() => {
    const entry = filtered[activeIdx];
    if (!entry) return;
    if (entry.builtinId) saveDocument(customThemeFromBuiltin(entry.builtinId));
    else if (entry.customId) setActiveFromLibrary(entry.customId);
    if (hovered) revertPreview();
    onClose();
    requestSettingsTab('appearance');
    window.dispatchEvent(new CustomEvent('haru:open-settings'));
  }, [filtered, activeIdx, saveDocument, setActiveFromLibrary, revertPreview, hovered, onClose]);

  // Scroll active item into view
  useEffect(() => {
    if (!open) return;
    const grid = gridRef.current;
    if (!grid) return;
    const children = grid.children;
    if (children[activeIdx]) {
      (children[activeIdx] as HTMLElement).scrollIntoView({ block: 'nearest' });
    }
  }, [activeIdx, open]);

  if (!open) return null;

  return (
    <AnimatePresence>
      <motion.div
        key="theme-picker-backdrop"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        exit={{ opacity: 0 }}
        transition={{ duration: 0.12 }}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 10000,
            background: 'color-mix(in srgb, var(--bg-deep) 62%, transparent)',
            display: 'flex',
            alignItems: 'flex-start',
            justifyContent: 'center',
            paddingTop: '18vh',
          }}
          onClick={() => {
            if (hovered) revertPreview();
            onClose();
          }}
        >
        <motion.div
          key="theme-picker-panel"
          role="dialog"
          aria-modal="true"
          aria-label="Choose a theme"
          initial={{ opacity: 0, y: 8, scale: 0.97 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: 8, scale: 0.97 }}
          transition={transitions.snappy}
          onClick={(e) => e.stopPropagation()}
          style={{
            width: 480,
            maxHeight: 520,
            display: 'flex',
            flexDirection: 'column',
            borderRadius: 'var(--radius-card)',
            border: '1px solid var(--border)',
            background: 'var(--bg-card, var(--bg-surface))',
            boxShadow: 'var(--elevation-modal), 0 0 0 1px var(--border)',
            overflow: 'hidden',
          }}
          onKeyDown={handleKeyDown}
        >
          {/* Search input */}
          <div
            style={{
              padding: '12px 14px',
              borderBottom: '1px solid var(--border)',
              display: 'flex',
              alignItems: 'center',
              gap: 8,
            }}
          >
            <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.75} color="var(--text-muted)" />
            <input
              ref={inputRef}
              value={query}
              role="combobox"
              aria-expanded="true"
              aria-controls="haru-theme-listbox"
              aria-activedescendant={
                filtered[activeIdx] ? `haru-theme-opt-${activeIdx}` : undefined
              }
              aria-label="Search themes"
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveIdx(0);
              }}
              placeholder="Search themes..."
              style={{
                flex: 1,
                background: 'transparent',
                border: 'none',
                outline: 'none',
                color: 'var(--text-main)',
                fontSize: 'var(--font-sm)',
                fontFamily: 'var(--font-sans)',
              }}
            />
            <span className="haru-kbd">esc</span>
          </div>

          {/* Theme grid */}
          <ScrollArea style={{ flex: 1, minHeight: 0 }}>
          <div
            id="haru-theme-listbox"
            ref={gridRef}
            role="listbox"
            aria-label="Themes"
            style={{
              padding: 6,
            }}
          >
            {filtered.length === 0 && (
              <div
                style={{
                  padding: '24px 0',
                  textAlign: 'center',
                  color: 'var(--text-muted)',
                  fontSize: 'var(--font-xs)',
                  fontFamily: 'var(--font-sans)',
                }}
              >
                No matching themes
              </div>
            )}
            {filtered.map((t, i) => {
              const isActive = t.key === activeKey && !hovered;
              const isHovered = hovered === t.key;
              const isCurrent = i === activeIdx;
              return (
                <button
                  key={t.key}
                  id={`haru-theme-opt-${i}`}
                  role="option"
                  aria-selected={isActive}
                  onMouseEnter={() => previewTheme(t)}
                  onMouseLeave={() => revertPreview()}
                  onClick={() => confirmTheme(t)}
                  style={{
                    width: '100%',
                    display: 'flex',
                    alignItems: 'center',
                    gap: 10,
                    padding: '8px 10px',
                    borderRadius: 'var(--radius-sm)',
                    border: isCurrent ? '1px solid var(--accent)' : '1px solid transparent',
                    background: isActive ? 'var(--bg-active)' : isHovered ? 'var(--bg-hover)' : 'transparent',
                    cursor: 'pointer',
                    transition: 'background 0.1s, border-color 0.1s',
                    textAlign: 'left',
                  }}
                >

                  {/* Swatch */}
                  <ThemeSwatches colors={t.swatch} size={12} max={5} />
                  {/* Label */}
                  <span
                    style={{
                      flex: 1,
                      fontSize: 'var(--font-xs)',
                      fontFamily: 'var(--font-sans)',
                      color: isActive ? 'var(--accent)' : 'var(--text-main)',
                      fontWeight: isActive ? 600 : 400,
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {t.label}
                  </span>
                  {/* Mode badge */}
                  <span
                    style={{
                      fontSize: 'var(--font-3xs)',
                      fontFamily: 'var(--font-mono)',
                      color: 'var(--text-dim)',
                      padding: '1px 5px',
                      borderRadius: 3,
                      background: 'var(--bg-surface)',
                      border: '1px solid var(--border)',
                      textTransform: 'uppercase',
                      letterSpacing: '0.04em',
                      flexShrink: 0,
                    }}
                  >
                    {t.mode}
                  </span>
                  {/* Checkmark for current */}
                  {isActive && (
                    <PhosphorIcon
                      icon={Tick01Icon}
                      size={14}
                      strokeWidth={2.5}
                      color="var(--accent)"
                      style={{ flexShrink: 0 }}
                    />
                  )}
                </button>
              );
            })}
          </div>
          </ScrollArea>

          {/* Footer hint */}
          <div
            style={{
              padding: '8px 14px',
              borderTop: '1px solid var(--border)',
              display: 'flex',
              alignItems: 'center',
              gap: 12,
              fontSize: 'var(--font-3xs)',
              fontFamily: 'var(--font-sans)',
              color: 'var(--text-dim)',
            }}
            onKeyDown={(e) => e.stopPropagation()}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">?</span>
              <span className="haru-kbd">?</span>
              navigate
            </span>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">?</span>
              select
            </span>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">esc</span>
              close
            </span>
            <span style={{ flex: 1 }} />
            <button
              type="button"
              onClick={forkHighlighted}
              disabled={!filtered[activeIdx]}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                gap: 5,
                padding: '4px 9px',
                borderRadius: 6,
                border: '1px solid var(--border)',
                background: 'var(--bg-card)',
                color: filtered[activeIdx] ? 'var(--text-main)' : 'var(--text-faint)',
                fontSize: 'var(--font-3xs)',
                fontFamily: 'var(--font-sans)',
                fontWeight: 500,
                cursor: filtered[activeIdx] ? 'pointer' : 'default',
              }}
            >
              <PhosphorIcon icon={PencilEdit02Icon} size={12} strokeWidth={1.5} color="currentColor" />
              <span>{filtered[activeIdx]?.customId ? 'Edit this theme' : 'Customise this theme'}</span>
            </button>
          </div>
        </motion.div>
      </motion.div>
    </AnimatePresence>
  );
}
