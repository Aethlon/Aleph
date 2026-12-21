import { useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../../PhosphorIcon';
import { Button } from '../../ui/button';
import { ButtonGroup } from '../../ui/button-group';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '../../ui/DropdownMenu';
import {
  CaretDownIcon,
  CheckIcon,
  WarningCircleIcon as AlertCircleIcon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  TrashIcon as Delete02Icon,
  DownloadSimpleIcon as Download01Icon,
  PlusIcon as Add01Icon,
  MagnifyingGlassIcon as Search01Icon,
  UploadSimpleIcon as Upload01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import {
  THEMES,
  CUSTOM_THEME_TOKENS,
  CUSTOM_THEME_TOKEN_GROUP_LABELS,
  completeCustomTheme,
  type CustomTheme,
  type CustomThemeMode,
  type CustomThemeTokenGroup,
} from '../../../lib/theme/themes';
import {
  blankCustomTheme,
  customThemeFileName,
  customThemeFromBuiltin,
  isThemeColorValue,
  resolveCustomTheme,
  type CustomThemeDocument,
  type ThemeValidationError,
} from '../../../lib/theme/schema';
import {
  adoptLegacyCustomThemes,
  customThemeDocumentsForMode,
  useCustomThemeLibrary,
} from '../../../lib/theme/library';
import { exportCustomThemeFile, importCustomThemeFile } from '../../../lib/theme/themeFile';
import {
  appFontChoices as appFontFamilies,
  ensureFontsLoaded,
  formatBytes,
  installPickedFonts,
  useFontStore,
  type FontIssue,
} from '../../../lib/fonts';
import {
  Section,
  CustomDropdown,
  SettingRow,
  NumberSlider,
  Segmented,
  Switch,
  GhostButton,
  F,
  easeSnappy,
} from '../../../packages/settings/shared';
import { useEditorSettings, EDITOR_SETTINGS_DEFAULTS, INSTALLED_EDITOR_FONT_PREFIX } from '../../../lib/editor/editorSettings';
import {
  APP_FONT_SIZE_MIN,
  APP_FONT_SIZE_MAX,
  TERMINAL_FONT_SIZE_MIN,
  TERMINAL_FONT_SIZE_MAX,
} from '../../../store/uiStore';
import ThemePicker, { type ThemeChoice } from '../ThemePicker';
import {
  imageFileToDataUrl,
  readHomeBackground,
  readHomeDither,
  saveHomeBackground,
  saveHomeDither,
} from '../../../agent-window/canvas/homeBackground';
import './appearance-tab.css';

/* --- Font presets --- */

/* Inside the 9–22px slider, not at its edges: the extremes are reachable by
   dragging, and a preset row pinned to the limits reads as if those were the
   only two sizes the app has. */
const FONT_PRESETS = [
  { label: 'Small', size: 13 },
  { label: 'Default', size: 15 },
  { label: 'Comfortable', size: 17 },
  { label: 'Large', size: 19 },
];

const MODE_OPTIONS = [
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
  { value: 'system', label: 'System' },
];

const TOKEN_GROUP_ORDER: CustomThemeTokenGroup[] = ['surfaces', 'text', 'accent', 'borders', 'status'];

const APPEARANCE_OPTIONS = [
  { value: 'base' as const, label: 'Base' },
  { value: 'contrast' as const, label: 'High contrast' },
];

/* --- Helpers --- */

function customSwatch(tokens: CustomTheme | null, mode: CustomThemeMode): string[] {
  const t = completeCustomTheme(tokens, mode);
  return [t.accent, t.bgDeep, t.bgBase, t.bgSurface];
}

/** `<input type="color">` only accepts `#rrggbb`, so anything else is lifted to one. */
function toColorInputValue(value: string): string {
  const v = value.trim();
  if (/^#[0-9a-f]{6}$/i.test(v)) return v.toLowerCase();
  if (/^#[0-9a-f]{3}$/i.test(v)) {
    return `#${v[1]}${v[1]}${v[2]}${v[2]}${v[3]}${v[3]}`.toLowerCase();
  }
  return '#000000';
}

function MiniPreview({ tokens, contrast }: { tokens: CustomTheme; contrast: boolean }) {
  const border = contrast ? tokens.textMuted : tokens.border;
  return (
    <div
      style={{
        borderRadius: 'var(--radius-card)',
        background: tokens.bgDeep,
        border: `1px solid ${border}`,
        padding: 10,
        display: 'flex',
        flexDirection: 'column',
        gap: 8,
        overflow: 'hidden',
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
        <div style={{ width: 9, height: 9, borderRadius: '50%', background: tokens.accent, flexShrink: 0 }} />
        <div style={{ flex: 1, height: 12, borderRadius: 5, background: tokens.bgSurface }} />
        <div style={{ width: 30, height: 8, borderRadius: 4, background: tokens.bgCard }} />
      </div>
      <div style={{ display: 'flex', gap: 8 }}>
        <div
          style={{
            width: '38%',
            borderRadius: 'var(--radius-input)',
            background: tokens.bgSurface,
            padding: 8,
            display: 'flex',
            flexDirection: 'column',
            gap: 5,
          }}
        >
          <div style={{ height: 5, borderRadius: 3, background: tokens.textMuted, width: '80%' }} />
          <div style={{ height: 5, borderRadius: 3, background: tokens.textMuted, width: '55%' }} />
        </div>
        <div
          style={{
            flex: 1,
            borderRadius: 'var(--radius-input)',
            background: tokens.bgBase,
            padding: 8,
            display: 'flex',
            flexDirection: 'column',
            gap: 5,
          }}
        >
          <div style={{ height: 5, borderRadius: 3, background: tokens.textMain, width: '70%' }} />
          <div style={{ height: 5, borderRadius: 3, background: tokens.textMuted, width: '90%' }} />
          <div style={{ height: 5, borderRadius: 3, background: tokens.textDim, width: '60%' }} />
        </div>
      </div>
    </div>
  );
}

function GroupLabel({ children }: { children: string }) {
  return (
    <div
      style={{
        fontSize: 'var(--font-3xs)',
        fontFamily: F.mono,
        fontWeight: 400,
        color: 'var(--text-dim)',
        textTransform: 'uppercase' as const,
        letterSpacing: '0.1em',
        marginTop: 6,
      }}
    >
      {children}
    </div>
  );
}

/**
 * One authored token. The hex field keeps its own draft while focused so a
 * half-typed `#1a2` is not thrown away on every keystroke, and only a value the
 * schema accepts is written back - an invalid one is reported inline instead of
 * being committed as a token the app cannot render.
 */
function ColorField({
  label,
  cssVar,
  value,
  inherited,
  onChange,
}: {
  label: string;
  cssVar: string;
  value: string;
  inherited: boolean;
  onChange: (next: string) => void;
}) {
  const [text, setText] = useState(value);
  const [focused, setFocused] = useState(false);
  useEffect(() => {
    if (!focused) setText(value);
  }, [value, focused]);

  const valid = isThemeColorValue(text);

  const commit = (raw: string) => {
    setText(raw);
    if (isThemeColorValue(raw)) onChange(raw.trim());
  };

  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
      <span
        title={inherited ? `${cssVar} — inherited` : cssVar}
        style={{
          flex: 1,
          minWidth: 0,
          display: 'flex',
          alignItems: 'center',
          gap: 6,
          fontSize: 'var(--font-xs)',
          color: 'var(--text-muted)',
          fontFamily: F.sans,
        }}
      >
        {inherited && (
          <span
            aria-hidden
            style={{
              width: 5,
              height: 5,
              borderRadius: '50%',
              background: 'var(--text-faint)',
              flexShrink: 0,
            }}
          />
        )}
        <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{label}</span>
      </span>
      <input
        type="color"
        aria-label={`${label} swatch`}
        value={toColorInputValue(value)}
        onChange={(e) => commit(e.target.value)}
        style={{
          width: 30,
          height: 30,
          padding: 0,
          border: '1px solid var(--border)',
          borderRadius: 7,
          background: 'var(--bg-card)',
          cursor: 'pointer',
          flexShrink: 0,
        }}
      />
      <input
        type="text"
        aria-label={`${label} hex value`}
        aria-invalid={!valid}
        value={text}
        spellCheck={false}
        onChange={(e) => commit(e.target.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => {
          setFocused(false);
          setText(value);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            e.preventDefault();
            setText(value);
          }
        }}
        style={{
          width: 96,
          padding: '6px 8px',
          borderRadius: '6px',
          border: `1px solid ${valid ? 'var(--border)' : 'var(--error)'}`,
          background: 'var(--bg-card)',
          color: valid ? 'var(--text-main)' : 'var(--error)',
          fontSize: 'var(--font-2xs)',
          fontFamily: F.mono,
          outline: 'none',
          flexShrink: 0,
        }}
      />
    </div>
  );
}

function Notice({ tone, children }: { tone: 'ok' | 'bad'; children: React.ReactNode }) {
  const bad = tone === 'bad';
  return (
    <div
      role={bad ? 'alert' : 'status'}
      style={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: 8,
        padding: '9px 12px',
        borderRadius: 'var(--radius-input)',
        background: 'var(--bg-card)',
        border: `1px solid color-mix(in srgb, var(--${bad ? 'error' : 'success'}) 40%, transparent)`,
        color: bad ? 'var(--error)' : 'var(--text-muted)',
        fontSize: 'var(--font-2xs)',
        fontFamily: F.sans,
        lineHeight: 1.5,
      }}
    >
      <PhosphorIcon
        icon={bad ? AlertCircleIcon : CheckmarkCircle01Icon}
        size={13}
        strokeWidth={1.5}
        color="currentColor"
      />
      <span style={{ minWidth: 0, wordBreak: 'break-word' }}>{children}</span>
    </div>
  );
}

/* --- Custom theme editor --- */

interface PanelState {
  tone: 'ok' | 'bad';
  text: string;
}

function CustomThemePanel({ mode }: { mode: CustomThemeMode }) {
  const documents = useCustomThemeLibrary((s) => s.documents);
  const activeId = useCustomThemeLibrary((s) => s.active[mode]);
  const saveDocument = useCustomThemeLibrary((s) => s.saveDocument);
  const removeDocument = useCustomThemeLibrary((s) => s.removeDocument);
  const setActive = useCustomThemeLibrary((s) => s.setActive);

  const darkThemeId = useStore((s) => s.darkThemeId);
  const lightThemeId = useStore((s) => s.lightThemeId);
  const slot = mode === 'dark' ? 'custom-dark' : 'custom-light';
  const active = (mode === 'dark' ? darkThemeId : lightThemeId) === slot;

  const [query, setQuery] = useState('');
  const [nameDraft, setNameDraft] = useState<string | null>(null);
  const [notice, setNotice] = useState<PanelState | null>(null);
  const [errors, setErrors] = useState<ThemeValidationError[]>([]);
  const [busy, setBusy] = useState(false);

  const document = useMemo(
    () => (activeId ? documents.find((d) => d.id === activeId) ?? null : null),
    [documents, activeId],
  );
  const others = useMemo(() => customThemeDocumentsForMode({ documents }, mode), [documents, mode]);
  const resolved = useMemo(
    () => (document ? resolveCustomTheme(document) : completeCustomTheme(null, mode)),
    [document, mode],
  );

  useEffect(() => {
    setNameDraft(null);
  }, [activeId, mode]);

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    return TOKEN_GROUP_ORDER.map((group) => ({
      group,
      tokens: CUSTOM_THEME_TOKENS.filter(
        (t) =>
          t.group === group &&
          (!q ||
            t.label.toLowerCase().includes(q) ||
            t.key.toLowerCase().includes(q) ||
            t.cssVar.toLowerCase().includes(q)),
      ),
    })).filter((g) => g.tokens.length > 0);
  }, [query]);

  const patch = (next: Partial<CustomThemeDocument>) => {
    if (!document) return;
    saveDocument({ ...document, ...next });
  };

  const setToken = (key: string, value: string) => {
    if (!document) return;
    saveDocument({ ...document, tokens: { ...document.tokens, [key]: value } });
    setNotice(null);
  };

  /**
   * "Start from" is the base of the theme being edited, not a way to spawn a
   * second copy of it: picking a built-in swaps the base and copies that
   * theme's colours, so the difference between the two meanings never leaves a
   * near-duplicate document behind in the library.
   */
  const fork = (builtinId: string) => {
    const source =
      builtinId === '__blank__' ? blankCustomTheme(mode) : customThemeFromBuiltin(builtinId);
    const label = source.base ? labelOfTheme(source.base) : 'the Haru defaults';
    if (!document) {
      saveDocument({ ...source, name: uniqueName(others, source.name) });
    } else {
      saveDocument({ ...document, name: document.name, base: source.base, tokens: source.tokens });
    }
    setNotice({ tone: 'ok', text: `Started from ${label}.` });
    setErrors([]);
  };

  const doImport = async () => {
    setBusy(true);
    try {
      const outcome = await importCustomThemeFile();
      if (outcome.status === 'cancelled') return;
      if (outcome.status === 'invalid') {
        setErrors(outcome.errors);
        setNotice({ tone: 'bad', text: `That file is not a valid Haru theme (${outcome.errors.length} problem${outcome.errors.length === 1 ? '' : 's'}).` });
        return;
      }
      if (outcome.status === 'failed') {
        setNotice({ tone: 'bad', text: outcome.message });
        return;
      }
      // A file carries its own mode, so it lands in that mode's slot even when
      // the other panel's Import button was pressed - coercing it to this
      // panel's mode would silently relight a light theme as a dark one.
      const doc = { ...outcome.document, name: uniqueName(others, outcome.document.name) };
      setErrors([]);
      setNotice({
        tone: 'ok',
        text: `Imported "${doc.name}" as the ${doc.mode} theme.`,
      });
      saveDocument(doc);
      setActive(doc.mode, doc.id);
    } finally {
      setBusy(false);
    }
  };

  const doExport = async () => {
    if (!document) return;
    setBusy(true);
    try {
      const outcome = await exportCustomThemeFile(document);
      if (outcome.status === 'cancelled') return;
      if (outcome.status === 'failed') {
        setNotice({ tone: 'bad', text: outcome.message });
        return;
      }
      setNotice({ tone: 'ok', text: `Saved ${customThemeFileName(document.name)}` });
    } finally {
      setBusy(false);
    }
  };

  const doReset = () => {
    if (!document) return;
    // Keeps the document's id: a reset has to edit the theme in place, and a
    // fresh id here would leave the original as an orphan in the library.
    const source = document.base
      ? customThemeFromBuiltin(document.base)
      : blankCustomTheme(mode);
    saveDocument({
      ...document,
      name: document.name,
      base: source.base,
      tokens: source.tokens,
    });
    setNotice({ tone: 'ok', text: 'Restored the starting colours.' });
    setErrors([]);
  };

  const forkOptions = [
    { value: '__blank__', label: 'Haru defaults' },
    ...THEMES.filter((t) => t.mode === mode).map((t) => ({ value: t.id, label: t.label })),
  ];

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 14,
        padding: 16,
        borderRadius: 'var(--radius-card)',
        background: 'var(--bg-surface)',
        boxShadow: 'var(--dock-ring)',
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap' }}>
        <span style={{ fontSize: 'var(--font-sm)', fontWeight: 600, color: 'var(--text-main)', fontFamily: F.sans }}>
          {mode === 'dark' ? 'Dark custom theme' : 'Light custom theme'}
        </span>
        <Switch
          on={active}
          label={`Use the custom ${mode} theme`}
          onToggle={() => {
            if (active) {
              setActive(mode, null);
              return;
            }
            if (document) {
              setActive(mode, document.id);
              return;
            }
            // Nothing to turn on yet: seed a theme from this mode's built-in and
            // activate it, or the switch would snap straight back to "Off".
            const seed = customThemeFromBuiltin(mode === 'dark' ? 'dark' : 'light');
            const created = { ...seed, name: uniqueName(others, seed.name) };
            saveDocument(created);
            setActive(mode, created.id);
          }}
        />
      </div>

      {document && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <SettingRow label="Theme name" hint="The name shown in the theme list and written into the exported file.">
            <input
              type="text"
              aria-label="Custom theme name"
              value={nameDraft ?? document.name}
              onChange={(e) => setNameDraft(e.target.value)}
              onBlur={() => {
                const next = (nameDraft ?? '').trim();
                if (next && next !== document.name) {
                  const renamed = { ...document, name: uniqueName(others, next, document.name) };
                  saveDocument(renamed);
                }
                setNameDraft(null);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter') (e.target as HTMLInputElement).blur();
              }}
              spellCheck={false}
              style={{
                width: 200,
                padding: '6px 8px',
                borderRadius: '6px',
                border: '1px solid var(--border)',
                background: 'var(--bg-card)',
                color: 'var(--text-main)',
                fontSize: 'var(--font-xs)',
                fontFamily: F.sans,
                outline: 'none',
              }}
            />
          </SettingRow>

          <SettingRow
            label="Start from"
            hint="Forking a built-in theme copies every colour it sets, so only your differences are left to edit."
          >
            <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
              <CustomDropdown
                value={document.base ?? '__blank__'}
                onChange={fork}
                options={forkOptions}
                placeholder="Built-in theme"
              />
              <GhostButton onClick={doReset} title="Restore this theme's starting colours">
                Reset
              </GhostButton>
            </div>
          </SettingRow>

          <SettingRow
            label="Contrast"
            hint="High contrast lifts every border, hairline and hover wash. The rest of the palette is unchanged."
          >
            <Segmented
              ariaLabel="Custom theme contrast"
              value={document.appearance}
              options={APPEARANCE_OPTIONS}
              onChange={(appearance) => patch({ appearance })}
            />
          </SettingRow>
        </div>
      )}

      <div style={{ display: 'flex', gap: 24, alignItems: 'flex-start', flexWrap: 'wrap' }}>
        <div style={{ flex: '1 1 320px', display: 'flex', flexDirection: 'column', gap: 10, minWidth: 0 }}>
          {!document ? (
            <div
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
                alignItems: 'flex-start',
                padding: '20px 16px',
                borderRadius: 10,
                background: 'var(--bg-base)',
                boxShadow: 'var(--dock-ring)',
              }}
            >
              <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans, lineHeight: 1.5 }}>
                No custom {mode} theme yet. Start from a built-in one - every colour it sets comes with it.
              </span>
              <CustomDropdown
                value=""
                onChange={fork}
                options={forkOptions}
                placeholder={`Start from a built-in ${mode} theme`}
              />
              <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                <motion.button
                  whileTap={{ scale: 0.97 }}
                  transition={easeSnappy}
                  onClick={() => fork('__blank__')}
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 7,
                    padding: '6px 12px',
                    borderRadius: 'var(--radius-input)',
                    border: '1px solid var(--border)',
                    background: 'var(--bg-card)',
                    color: 'var(--text-main)',
                    fontSize: 'var(--font-xs)',
                    fontFamily: F.sans,
                    fontWeight: 500,
                    cursor: 'pointer',
                  }}
                >
                  <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.5} color="currentColor" />
                  <span>Blank {mode} theme</span>
                </motion.button>
                <GhostButton onClick={doImport} disabled={busy} title="Import a .haru-theme.json">
                  Import
                </GhostButton>
              </div>
            </div>
          ) : (
            <>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 8,
                  padding: '7px 10px',
                  borderRadius: 'var(--radius-input)',
                  border: '1px solid var(--border)',
                  background: 'var(--bg-base)',
                }}
              >
                <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
                <input
                  type="search"
                  aria-label="Search theme tokens"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="Search tokens"
                  style={{
                    flex: 1,
                    minWidth: 0,
                    background: 'transparent',
                    border: 'none',
                    outline: 'none',
                    color: 'var(--text-main)',
                    fontSize: 'var(--font-xs)',
                    fontFamily: F.sans,
                  }}
                />
                {query && (
                  <button
                    type="button"
                    onClick={() => setQuery('')}
                    style={{
                      border: 'none',
                      background: 'transparent',
                      color: 'var(--text-dim)',
                      fontSize: 'var(--font-2xs)',
                      fontFamily: F.mono,
                      cursor: 'pointer',
                    }}
                  >
                    clear
                  </button>
                )}
              </div>

              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                {groups.length === 0 && (
                  <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
                    No token matches "{query}".
                  </span>
                )}
                {groups.map(({ group, tokens }) => (
                  <div key={group} style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                    <GroupLabel>{CUSTOM_THEME_TOKEN_GROUP_LABELS[group]}</GroupLabel>
                    {tokens.map((meta) => (
                      <ColorField
                        key={meta.key}
                        label={meta.label}
                        cssVar={meta.cssVar}
                        value={resolved[meta.key]}
                        inherited={!(meta.key in document.tokens)}
                        onChange={(v) => setToken(meta.key, v)}
                      />
                    ))}
                  </div>
                ))}
              </div>
            </>
          )}
        </div>

        <div style={{ width: 200, flexShrink: 0 }}>
          <GroupLabel>live preview</GroupLabel>
          <MiniPreview tokens={resolved} contrast={document?.appearance === 'contrast'} />
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 12 }}>
            <motion.button
              whileTap={{ scale: 0.97 }}
              transition={easeSnappy}
              onClick={doImport}
              disabled={busy}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                justifyContent: 'center',
                gap: 7,
                padding: '7px 10px',
                borderRadius: 'var(--radius-input)',
                border: '1px solid var(--border)',
                background: 'var(--bg-card)',
                color: busy ? 'var(--text-dim)' : 'var(--text-main)',
                fontSize: 'var(--font-2xs)',
                fontFamily: F.sans,
                fontWeight: 500,
                cursor: busy ? 'default' : 'pointer',
              }}
            >
              <PhosphorIcon icon={Upload01Icon} size={13} strokeWidth={1.5} color="currentColor" />
              <span>Import</span>
            </motion.button>
            <motion.button
              whileTap={{ scale: 0.97 }}
              transition={easeSnappy}
              onClick={doExport}
              disabled={busy || !document}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                justifyContent: 'center',
                gap: 7,
                padding: '7px 10px',
                borderRadius: 'var(--radius-input)',
                border: '1px solid var(--border)',
                background: 'var(--bg-card)',
                color: !document || busy ? 'var(--text-dim)' : 'var(--text-main)',
                fontSize: 'var(--font-2xs)',
                fontFamily: F.sans,
                fontWeight: 500,
                cursor: !document || busy ? 'default' : 'pointer',
              }}
            >
              <PhosphorIcon icon={Download01Icon} size={13} strokeWidth={1.5} color="currentColor" />
              <span>Export</span>
            </motion.button>
            {document && (
              <GhostButton
                onClick={() => {
                  removeDocument(document.id);
                  setNotice({ tone: 'ok', text: `Removed "${document.name}".` });
                }}
                tone="danger"
                title={`Remove ${document.name} from the library`}
              >
                Remove theme
              </GhostButton>
            )}
          </div>
        </div>
      </div>

      {errors.length > 0 && (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <GroupLabel>could not import</GroupLabel>
          {errors.slice(0, 8).map((e, i) => (
            <span
              key={`${e.path}-${i}`}
              style={{
                fontSize: 'var(--font-2xs)',
                fontFamily: F.mono,
                color: 'var(--error)',
                wordBreak: 'break-word',
              }}
            >
              {e.path ? `${e.path} — ${e.message}` : e.message}
            </span>
          ))}
          {errors.length > 8 && (
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
              and {errors.length - 8} more
            </span>
          )}
        </div>
      )}

      {notice && <Notice tone={notice.tone}>{notice.text}</Notice>}
    </div>
  );
}

function labelOfTheme(id: string): string {
  return THEMES.find((t) => t.id === id)?.label ?? id;
}

function uniqueName(others: CustomThemeDocument[], wanted: string, ignore?: string): string {
  const taken = new Set(others.map((d) => d.name.toLowerCase()).filter((n) => n !== ignore?.toLowerCase()));
  if (!taken.has(wanted.toLowerCase())) return wanted;
  for (let n = 2; n < 100; n += 1) {
    const candidate = `${wanted} ${n}`;
    if (!taken.has(candidate.toLowerCase())) return candidate;
  }
  return `${wanted} ${Date.now()}`;
}

/* --- Installed fonts --- */

function InstalledFontsPanel() {
  const fonts = useFontStore((s) => s.fonts);
  const status = useFontStore((s) => s.status);
  const problems = useFontStore((s) => s.problems);
  const refresh = useFontStore((s) => s.refresh);
  const remove = useFontStore((s) => s.remove);

  const appFontFamily = useStore((s) => s.appFontFamily);
  const setAppFontFamily = useStore((s) => s.setAppFontFamily);
  const editorFontFamily = useEditorSettings((s) => s.fontFamily);
  const setEditorFontFamily = useEditorSettings((s) => s.setFontFamily);

  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<PanelState | null>(null);

  useEffect(() => {
    void ensureFontsLoaded();
  }, []);

  const add = async () => {
    setBusy(true);
    try {
      const result = await installPickedFonts();
      if (!result) return;
      const added = result.installed.length;
      const failed = result.errors.length;
      if (added === 0 && failed === 0) return;
      setNotice({
        tone: failed > 0 ? 'bad' : 'ok',
        text:
          failed > 0
            ? `Installed ${added}. ${failed} file${failed === 1 ? '' : 's'} rejected: ${result.errors
                .slice(0, 2)
                .map((e) => e.message)
                .join(' · ')}`
            : `Installed ${added} font${added === 1 ? '' : 's'}.`,
      });
    } catch (e) {
      setNotice({ tone: 'bad', text: e instanceof Error ? e.message : String(e) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12, maxWidth: 760 }}>
      <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
        <motion.button
          whileTap={{ scale: 0.97 }}
          transition={easeSnappy}
          onClick={add}
          disabled={busy}
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 7,
            padding: '7px 12px',
            borderRadius: 'var(--radius-input)',
            border: '1px solid var(--accent)',
            background: 'var(--bg-card)',
            color: busy ? 'var(--text-dim)' : 'var(--accent)',
            fontSize: 'var(--font-xs)',
            fontFamily: F.sans,
            fontWeight: 500,
            cursor: busy ? 'default' : 'pointer',
          }}
        >
          <PhosphorIcon icon={Add01Icon} size={14} strokeWidth={1.5} color="currentColor" />
          <span>Add font</span>
        </motion.button>
        <GhostButton onClick={() => void refresh()} title="Re-scan the font directory" disabled={status === 'loading'}>
          Rescan
        </GhostButton>
        <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
          {status === 'loading'
            ? 'Reading your font folder…'
            : fonts.length === 0
              ? 'No fonts installed yet.'
              : `${fonts.length} font${fonts.length === 1 ? '' : 's'} installed.`}
        </span>
      </div>

      {fonts.length === 0 ? (
        <div
          style={{
            padding: '18px 16px',
            borderRadius: 10,
            background: 'var(--bg-base)',
            boxShadow: 'var(--dock-ring)',
            fontSize: 'var(--font-xs)',
            color: 'var(--text-muted)',
            fontFamily: F.sans,
            lineHeight: 1.5,
          }}
        >
          Add a .ttf, .otf, .woff2 or .woff file to use it in the app and the editor. It is copied into
          Haru's own data folder, never into a project.
        </div>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {fonts.map((font) => {
            const stack = `'${font.family.replace(/'/g, '')}', sans-serif`;
            // The app font is stored as a plain family name (it is written
            // straight into `--font-sans`), the editor font as an id that
            // `editorFontStack` resolves to a stack.
            const isUi = appFontFamily === font.family;
            const isEditor = editorFontFamily === `${INSTALLED_EDITOR_FONT_PREFIX}${font.fileName}`;
            return (
              <div
                key={font.fileName}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  gap: 12,
                  padding: '10px 12px',
                  borderRadius: 'var(--radius-input)',
                  background: 'var(--bg-base)',
                  boxShadow: 'var(--dock-ring)',
                }}
              >
                <span style={{ flex: 1, minWidth: 0 }}>
                  <span
                    style={{
                      display: 'block',
                      fontFamily: stack,
                      fontSize: 'var(--font-sm)',
                      color: 'var(--text-main)',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {font.label}
                  </span>
                  <span
                    style={{
                      display: 'block',
                      fontSize: 'var(--font-3xs)',
                      fontFamily: F.mono,
                      color: 'var(--text-dim)',
                      marginTop: 2,
                    }}
                  >
                    {font.family} · {font.format} · {font.weight}
                    {font.italic ? ' italic' : ''} · {formatBytes(font.sizeBytes)}
                  </span>
                </span>
                <motion.button
                  whileTap={{ scale: 0.97 }}
                  transition={easeSnappy}
                  onClick={() => setAppFontFamily(font.family)}
                  disabled={isUi}
                  title="Use this family for the app text"
                  style={{
                    padding: '5px 10px',
                    borderRadius: 'var(--radius-input)',
                    border: `1px solid ${isUi ? 'var(--accent)' : 'var(--border)'}`,
                    background: isUi ? 'var(--overlay-active)' : 'var(--bg-card)',
                    color: isUi ? 'var(--accent)' : 'var(--text-muted)',
                    fontSize: 'var(--font-2xs)',
                    fontFamily: F.sans,
                    fontWeight: 500,
                    cursor: isUi ? 'default' : 'pointer',
                  }}
                >
                  {isUi ? 'In the UI' : 'Use for UI'}
                </motion.button>
                <motion.button
                  whileTap={{ scale: 0.97 }}
                  transition={easeSnappy}
                  onClick={() => setEditorFontFamily(`${INSTALLED_EDITOR_FONT_PREFIX}${font.fileName}`)}
                  disabled={isEditor}
                  title="Use this family in the editor"
                  style={{
                    padding: '5px 10px',
                    borderRadius: 'var(--radius-input)',
                    border: `1px solid ${isEditor ? 'var(--accent)' : 'var(--border)'}`,
                    background: isEditor ? 'var(--overlay-active)' : 'var(--bg-card)',
                    color: isEditor ? 'var(--accent)' : 'var(--text-muted)',
                    fontSize: 'var(--font-2xs)',
                    fontFamily: F.sans,
                    fontWeight: 500,
                    cursor: isEditor ? 'default' : 'pointer',
                  }}
                >
                  {isEditor ? 'In the editor' : 'Use for editor'}
                </motion.button>
                <button
                  type="button"
                  aria-label={`Remove ${font.label}`}
                  title={`Remove ${font.label}`}
                  onClick={() => {
                    void remove(font.fileName).then(
                      () => {
                        // A family that is gone must not stay selected: the UI
                        // font would resolve to the browser default and the
                        // editor id would fall back to JetBrains Mono, with
                        // nothing on screen saying so.
                        if (appFontFamily === font.family) setAppFontFamily('Inter');
                        if (editorFontFamily === `${INSTALLED_EDITOR_FONT_PREFIX}${font.fileName}`) {
                          setEditorFontFamily(EDITOR_SETTINGS_DEFAULTS.fontFamily);
                        }
                        setNotice({ tone: 'ok', text: `Removed ${font.label}.` });
                      },
                      (e: unknown) => setNotice({ tone: 'bad', text: e instanceof Error ? e.message : String(e) }),
                    );
                  }}
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    padding: 5,
                    border: 'none',
                    background: 'transparent',
                    color: 'var(--text-dim)',
                    cursor: 'pointer',
                  }}
                >
                  <PhosphorIcon icon={Delete02Icon} size={14} strokeWidth={1.5} color="currentColor" />
                </button>
              </div>
            );
          })}
        </div>
      )}

      {problems.length > 0 && (
        <Notice tone="bad">
          {problems.length} font{problems.length === 1 ? '' : 's'} could not be loaded:{' '}
          {problems.slice(0, 3).map((p: FontIssue) => `${p.source} (${p.message})`).join(' · ')}
        </Notice>
      )}

      {notice && <Notice tone={notice.tone}>{notice.text}</Notice>}

      <p style={{ margin: 0, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, lineHeight: 1.5 }}>
        Fonts live in Haru's data folder, so they are available on every launch and to every project. A file
        that is already installed is never overwritten — remove it first.
      </p>
    </div>
  );
}

/* -------------------------------------------------------------------------------
   Appearance Tab
   ------------------------------------------------------------------------------- */

export default function AppearanceTab() {
  const themeMode = useStore((s) => s.themeMode);
  const setThemeMode = useStore((s) => s.setThemeMode);
  const darkThemeId = useStore((s) => s.darkThemeId);
  const setDarkTheme = useStore((s) => s.setDarkTheme);
  const lightThemeId = useStore((s) => s.lightThemeId);
  const setLightTheme = useStore((s) => s.setLightTheme);
  const customDarkTheme = useStore((s) => s.customDarkTheme);
  const customLightTheme = useStore((s) => s.customLightTheme);
  const setCustomTheme = useStore((s) => s.setCustomTheme);
  const appFontSize = useStore((s) => s.appFontSize);
  const setAppFontSize = useStore((s) => s.setAppFontSize);
  const appFontFamily = useStore((s) => s.appFontFamily);
  const setAppFontFamily = useStore((s) => s.setAppFontFamily);
  const terminalFontSize = useStore((s) => s.terminalSettings.font_size);
  const setTerminalFontSize = useStore((s) => s.setTerminalFontSize);

  const documents = useCustomThemeLibrary((s) => s.documents);
  const activeDarkId = useCustomThemeLibrary((s) => s.active.dark);
  const activeLightId = useCustomThemeLibrary((s) => s.active.light);
  const installedFonts = useFontStore((s) => s.fonts);

  useEffect(() => {
    adoptLegacyCustomThemes();
  }, []);

  // One `custom-*` row per mode, labelled with whichever library document is
  // active - the slot is one id, so a second row with the same value would be
  // unselectable.
  const darkOptions = useMemo<ThemeChoice[]>(() => {
    const active = activeDarkId ? documents.find((d) => d.id === activeDarkId) : undefined;
    const shown = active ?? customThemeDocumentsForMode({ documents }, 'dark')[0];
    const tokens = shown ? resolveCustomTheme(shown) : completeCustomTheme(null, 'dark');
    return [
      ...THEMES.filter((t) => t.mode === 'dark').map((t) => ({ value: t.id, label: t.label, swatch: t.c.slice(0, 4), mode: t.mode })),
      {
        value: 'custom-dark',
        label: shown ? `${shown.name} (custom)` : 'Custom dark (your own colours)',
        swatch: customSwatch(tokens, 'dark'),
        mode: 'dark' as const,
      },
    ];
  }, [documents, activeDarkId]);

  const lightOptions = useMemo<ThemeChoice[]>(() => {
    const active = activeLightId ? documents.find((d) => d.id === activeLightId) : undefined;
    const shown = active ?? customThemeDocumentsForMode({ documents }, 'light')[0];
    const tokens = shown ? resolveCustomTheme(shown) : completeCustomTheme(null, 'light');
    return [
      ...THEMES.filter((t) => t.mode === 'light').map((t) => ({ value: t.id, label: t.label, swatch: t.c.slice(0, 4), mode: t.mode })),
      {
        value: 'custom-light',
        label: shown ? `${shown.name} (custom)` : 'Custom light (your own colours)',
        swatch: customSwatch(tokens, 'light'),
        mode: 'light' as const,
      },
    ];
  }, [documents, activeLightId]);

  const handleDarkChange = (id: string) => {
    if (id === 'custom-dark') {
      setCustomTheme('dark', completeCustomTheme(customDarkTheme, 'dark'));
      setDarkTheme('custom-dark');
    } else {
      setDarkTheme(id);
    }
  };

  const handleLightChange = (id: string) => {
    if (id === 'custom-light') {
      setCustomTheme('light', completeCustomTheme(customLightTheme, 'light'));
      setLightTheme('custom-light');
    } else {
      setLightTheme(id);
    }
  };

  const appFontChoices = useMemo(() => appFontFamilies(installedFonts), [installedFonts]);

  const [homeBg, setHomeBg] = useState<string | null>(() => readHomeBackground());
  const [homeDither, setHomeDither] = useState<boolean>(() => readHomeDither());
  const [homeBgNotice, setHomeBgNotice] = useState<string | null>(null);
  const homeBgInputRef = useRef<HTMLInputElement | null>(null);

  const pickHomeBg = async (file: File | null | undefined) => {
    if (!file) return;
    try {
      const dataUrl = await imageFileToDataUrl(file);
      if (!saveHomeBackground(dataUrl)) {
        setHomeBgNotice('That image is too large to store as a background.');
        return;
      }
      setHomeBg(dataUrl);
      setHomeBgNotice(null);
    } catch (cause) {
      setHomeBgNotice(cause instanceof Error ? cause.message : 'Could not use that image.');
    }
  };

  const clearHomeBg = () => {
    saveHomeBackground(null);
    setHomeBg(null);
    setHomeBgNotice(null);
  };

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      <div className="haru-appearance-intro">
        <h2>Theme</h2>
        <p>
          Choose how Aleph looks. Themes apply immediately; the mode decides which
          palette is active.
        </p>
      </div>

      <div className="haru-appearance-surface">
        <SettingRow
          label="Mode"
          hint="Follow the operating system, or pin light or dark."
        >
          <div className="haru-appearance-control">
            <DropdownMenu>
              <DropdownMenuTrigger>
                <Button variant="outline" size="sm" className="haru-appearance-menu-trigger">
                  {MODE_OPTIONS.find((option) => option.value === themeMode)?.label ?? 'System'}
                  <PhosphorIcon icon={CaretDownIcon} size={13} strokeWidth={1.6} color="currentColor" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="start" aria-label="Appearance mode">
                {MODE_OPTIONS.map((option) => (
                  <DropdownMenuItem
                    key={option.value}
                    role="menuitemradio"
                    checked={themeMode === option.value}
                    onSelect={() => setThemeMode(option.value as 'light' | 'dark' | 'system')}
                  >
                    <span style={{ flex: 1 }}>{option.label}</span>
                    {themeMode === option.value && (
                      <PhosphorIcon icon={CheckIcon} size={14} strokeWidth={2} color="currentColor" />
                    )}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        </SettingRow>

        <SettingRow
          label="Dark theme"
          hint="Used whenever the app is in dark mode."
        >
          <div className="haru-appearance-control">
            <ThemePicker
              label="Dark theme"
              value={darkThemeId}
              onChange={handleDarkChange}
              options={darkOptions}
            />
          </div>
        </SettingRow>

        <SettingRow
          label="Light theme"
          hint="Used whenever the app is in light mode."
        >
          <div className="haru-appearance-control">
            <ThemePicker
              label="Light theme"
              value={lightThemeId}
              onChange={handleLightChange}
              options={lightOptions}
            />
          </div>
        </SettingRow>
      </div>

      <Section title="New thread">
        <div className="haru-appearance-surface">
          <SettingRow
            label="Background image"
            hint="Shown behind the composer on the new-thread page. When set, the dither wash turns neutral instead of using the accent colour."
          >
            <div className="haru-appearance-control" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              <input
                ref={homeBgInputRef}
                type="file"
                accept="image/*"
                aria-label="Choose new thread background image"
                style={{ display: 'none' }}
                onChange={(event) => {
                  void pickHomeBg(event.target.files?.[0]);
                  event.target.value = '';
                }}
              />
              {homeBg && (
                <span
                  aria-hidden="true"
                  style={{
                    width: 44,
                    height: 30,
                    borderRadius: 6,
                    border: '1px solid var(--border-subtle)',
                    backgroundImage: `url("${homeBg}")`,
                    backgroundSize: 'cover',
                    backgroundPosition: 'center',
                  }}
                />
              )}
              <Button variant="outline" size="sm" onClick={() => homeBgInputRef.current?.click()}>
                {homeBg ? 'Change image' : 'Choose image'}
              </Button>
              {homeBg && (
                <Button
                  variant="ghost"
                  size="sm"
                  aria-label="Remove new thread background image"
                  onClick={clearHomeBg}
                >
                  Remove
                </Button>
              )}
            </div>
          </SettingRow>
          <SettingRow
            label="Dither effect"
            hint="Animated wash on the new-thread page. Turn off for a plain background."
          >
            <div className="haru-appearance-control">
              <Switch
                on={homeDither}
                label="New thread dither effect"
                onToggle={() => {
                  const next = !homeDither;
                  setHomeDither(next);
                  saveHomeDither(next);
                }}
              />
            </div>
          </SettingRow>
          {homeBgNotice && (
            <p role="status" style={{ margin: '0 0 8px', color: 'var(--warning)', fontSize: 'var(--font-2xs)' }}>
              {homeBgNotice}
            </p>
          )}
        </div>
      </Section>

      <Section title="Custom themes">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 20 }}>
          <p style={{ margin: 0, maxWidth: 640, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, lineHeight: 1.5 }}>
            A custom theme is a document you own: fork a built-in one, change the colours you care about, and
            import or export it as a <code style={{ fontFamily: F.mono }}>.haru-theme.json</code> file. Every
            colour a theme does not set is inherited, so a theme is never half-applied.
          </p>
          <CustomThemePanel mode="dark" />
          <CustomThemePanel mode="light" />
        </div>
      </Section>

      <Section title="Installed fonts">
        <InstalledFontsPanel />
      </Section>

      <Section title="Typography Stack & Font Family">
        <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(140px, 1fr))', gap: 10, maxWidth: 640 }}>
          {appFontChoices.map((f) => {
            const active = appFontFamily === f.id;
            return (
              <motion.button
                key={f.id}
                onClick={() => setAppFontFamily(f.id)}
                whileHover={{ scale: 1.02 }}
                whileTap={{ scale: 0.98 }}
                transition={easeSnappy}
                style={{
                  position: 'relative',
                  padding: '12px 14px',
                  borderRadius: 'var(--radius-input)',
                  border: active ? '1.5px solid var(--accent)' : '1px solid var(--border-strong)',
                  background: active ? 'var(--bg-hover)' : 'var(--bg-surface)',
                  color: active ? 'var(--accent)' : 'var(--text-main)',
                  fontFamily: f.stack,
                  fontSize: 'var(--font-sm)',
                  fontWeight: 500,
                  cursor: 'pointer',
                  textAlign: 'left',
                  transition: 'all 0.15s',
                }}
              >
                {f.label}
              </motion.button>
            );
          })}
        </div>
      </Section>

      <Section title="Font Size & Scale">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 14, maxWidth: 640 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 14 }}>
            <NumberSlider
              ariaLabel="App text size"
              value={appFontSize}
              min={APP_FONT_SIZE_MIN}
              max={APP_FONT_SIZE_MAX}
              step={1}
              suffix="px"
              onChange={setAppFontSize}
            />
          </div>
          <ButtonGroup role="group" aria-label="Text size presets" style={{ width: '100%' }}>
            {FONT_PRESETS.map((p) => (
              <Button
                key={p.label}
                variant={appFontSize === p.size ? 'default' : 'outline'}
                size="sm"
                aria-pressed={appFontSize === p.size}
                onClick={() => setAppFontSize(p.size)}
                style={{ flex: 1 }}
              >
                {p.label} <span style={{ opacity: 0.8, marginLeft: 4 }}>({p.size}px)</span>
              </Button>
            ))}
          </ButtonGroup>
          <div
            style={{
              padding: '16px 18px',
              borderRadius: 'var(--radius-card)',
              background: 'var(--bg-base)',
              boxShadow: 'var(--dock-ring)',
              marginTop: 4,
            }}
          >
            <p
              style={{
                margin: 0,
                // The scale floor IS --font-size-base, so the sample previews
                // the smallest text the app actually renders at this setting.
                fontSize: 'var(--font-3xs)',
                fontFamily: 'var(--font-sans)',
                fontWeight: 400,
                color: 'var(--text-main)',
                lineHeight: 1.5,
              }}
            >
              The quick brown fox jumps over the lazy dog.
            </p>
            <p style={{ margin: '8px 0 0', fontSize: 'var(--font-md)', color: 'var(--text-muted)' }}>
              The quick brown fox jumps over the lazy dog.
            </p>
            <p style={{ margin: '6px 0 0', fontSize: 'var(--font-2xs)', color: 'var(--text-muted)' }}>
              Typography Preview - Aleph Next-Gen Code Studio
            </p>
          </div>
          <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, lineHeight: 1.5, margin: 0 }}>
            Every text size in Haru is derived from this one value, so the whole
            application scales together. It reaches the agent window too.
          </p>
        </div>
      </Section>

      <Section title="Terminal Font Size">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow
            label="Terminal font size"
            hint="Kept separate from app text size - the terminal is a fixed-grid surface, so it does not follow the app's type scale."
          >
            <NumberSlider
              ariaLabel="Terminal font size"
              value={terminalFontSize}
              min={TERMINAL_FONT_SIZE_MIN}
              max={TERMINAL_FONT_SIZE_MAX}
              step={1}
              suffix="px"
              onChange={setTerminalFontSize}
            />
          </SettingRow>
        </div>
      </Section>
    </div>
  );
}
