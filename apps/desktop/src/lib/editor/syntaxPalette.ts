/**
 * The one semantic syntax palette.
 *
 * Every code surface HARU paints reads its colours from the roles defined
 * here: Monaco tokenizer rules, LSP semantic-token accents, fenced code blocks
 * in chat and article code. The palette is DATA - a role names the theme
 * tokens it may draw from, the contrast floor it must clear, the Monaco token
 * scopes it paints and the lezer (`@lezer/highlight`) classes it paints - so a
 * new token type is a row in this table, not a second colour list somewhere
 * else.
 *
 * Two properties are enforced rather than hoped for:
 *
 *   - Contrast. Each role carries a WCAG floor (ordinary code 4.5:1, comments
 *     and error/diff decorations 3:1) checked against BOTH the editor
 *     background and the chat card background, because the same colour is used
 *     on both surfaces. Low-contrast theme hues are lifted in lightness until
 *     they clear it.
 *   - Hue spacing. Themes often give `--accent` and `--success` almost the
 *     same hue (Ashen is green/green). Two roles that resolve within 16 degrees
 *     of each other are rotated apart - bounded to 32 degrees so the theme's
 *     identity survives - which is what stops "everything is the same green".
 *
 * Light themes get the same treatment in reverse: contrast enforcement darkens
 * a colour on a paper background, so a light theme ends up with darker,
 * saturated variants of the same role instead of a washed-out copy.
 *
 * This module is deliberately free of monaco imports: chat code blocks use it
 * without pulling the editor bundle in, and the contrast/spacing logic is
 * unit-testable in plain jsdom.
 */

// -- Types -------------------------------------------------------------------

/** The semantic roles every code surface shares. */
export type SyntaxRole =
  | 'keyword'
  | 'string'
  | 'number'
  | 'constant'
  | 'comment'
  | 'function'
  | 'type'
  | 'variable'
  | 'parameter'
  | 'property'
  | 'operator'
  | 'punctuation'
  | 'tag'
  | 'attribute'
  | 'regexp'
  | 'escape'
  | 'invalid'
  | 'diff-added'
  | 'diff-removed';

export type NeutralKey =
  | 'bg'
  | 'fg'
  | 'muted'
  | 'accent'
  | 'accent2'
  | 'info'
  | 'success'
  | 'warning'
  | 'error';

/**
 * One role's definition.
 *
 * `vars` is a preference list, not a requirement: the first theme token the
 * document actually defines wins, and `fallback` covers a document whose
 * stylesheet has not settled (the editor can mount before CSS does).
 */
export interface SyntaxRoleSpec {
  id: SyntaxRole;
  /** Human label, used by docs and test failure messages. */
  label: string;
  /** Theme custom properties to try, in order. */
  vars: readonly string[];
  /** Neutral colour when none of `vars` resolves. */
  fallback: NeutralKey;
  /** Minimum WCAG contrast against every background this role is painted on. */
  minContrast: number;
  /**
   * Saturation floor for chromatic base colours. `0` keeps the theme's own
   * tone - used for body-text roles where pushing saturation looks broken.
   */
  saturate: number;
  /** Comments are the one role that is conventionally italic. */
  italic?: boolean;
  /** Monaco token scopes this role paints (longest match wins in monaco). */
  monaco: readonly string[];
  /** Lezer classHighlighter classes (`tok-…`) this role paints. */
  lezer: readonly string[];
}

export interface SyntaxPaletteEntry {
  role: SyntaxRole;
  color: string;
  italic: boolean;
}

export interface SyntaxPalette {
  /** Stable identity of the theme state this palette was built from. */
  themeKey: string;
  background: string;
  surface: string;
  isDark: boolean;
  entries: Record<SyntaxRole, SyntaxPaletteEntry>;
  /** `--syn-*` custom properties for the chat/terminal CSS layer. */
  cssVars: Record<string, string>;
}

export interface SyntaxPaletteInput {
  /**
   * Stable identity of the theme (class + raw token values). Memoisation is
   * keyed on it, so equal keys return the same palette object.
   */
  themeKey: string;
  /** Editor background. */
  background: string;
  /** Chat code-card background; defaults to `background`. */
  surface?: string;
  isDark: boolean;
  /** Resolve a theme custom property to a `#rrggbb` value, or undefined. */
  getToken: (name: string) => string | undefined;
}

/** Structurally identical to monaco's `ITokenThemeRule`. */
export interface SyntaxThemeRule {
  token: string;
  foreground?: string;
  fontStyle?: string;
}

// -- Contrast floors ---------------------------------------------------------

/** Ordinary code must be readable as text. */
export const CONTRAST_CODE = 4.5;
/** Comments are allowed to recede, but still have to be readable. */
export const CONTRAST_COMMENT = 3;
/** Error and diff markers are decoration first, text second. */
export const CONTRAST_DECORATION = 3;

// -- Neutral fallbacks -------------------------------------------------------
// A fallback only matters before the stylesheet settles (or in a headless
// test), so it is derived from the document's own colours - the single theme
// authority has already written `color` / `background-color` and the token
// properties - rather than from a frozen table that would slowly stop matching
// the themes. When even that is unavailable, the ramp is generated from the
// mode, never a literal.

function mixHex(a: string, b: string, weightOfA: number): string {
  const ca = hexToRgb(a);
  const cb = hexToRgb(b);
  if (!ca || !cb) return a;
  const w = Math.min(1, Math.max(0, weightOfA));
  return rgbToHex(ca.r * w + cb.r * (1 - w), ca.g * w + cb.g * (1 - w), ca.b * w + cb.b * (1 - w));
}

/** A token's value, only when it is already a plain colour (no resolution). */
function liveToken(name: string): string | null {
  if (typeof document === 'undefined') return null;
  try {
    const parsed = parseColorString(getComputedStyle(document.documentElement).getPropertyValue(name).trim());
    return parsed && parsed.a > 0 ? rgbToHex(parsed.r, parsed.g, parsed.b) : null;
  } catch {
    return null;
  }
}

function documentRamp(isDark: boolean): { fg: string; bg: string; muted: string } {
  let fg = hslToHex(0, 0, isDark ? 0.92 : 0.12);
  let bg = hslToHex(0, 0, isDark ? 0.07 : 0.97);
  if (typeof document !== 'undefined') {
    try {
      const style = getComputedStyle(document.documentElement);
      const parsedFg = parseColorString(style.color);
      const parsedBg = parseColorString(style.backgroundColor);
      if (parsedFg && parsedFg.a > 0) fg = rgbToHex(parsedFg.r, parsedFg.g, parsedFg.b);
      if (parsedBg && parsedBg.a > 0) bg = rgbToHex(parsedBg.r, parsedBg.g, parsedBg.b);
    } catch {
      /* generated ramp */
    }
  }
  return { fg, bg, muted: mixHex(fg, bg, 0.55) };
}

/**
 * Neutral fallback for a role, in the active theme.
 *
 * `isDark` is passed by pure callers (palette construction knows the mode even
 * when no document exists); everything else reads the document.
 */
export function neutralHex(key: NeutralKey, isDark: boolean = !isLightDocument()): string {
  const ramp = documentRamp(isDark);
  switch (key) {
    case 'bg': return ramp.bg;
    case 'fg': return ramp.fg;
    case 'muted': return ramp.muted;
    case 'accent': return liveToken('--accent') ?? ramp.fg;
    case 'accent2': return liveToken('--accent-2') ?? ramp.muted;
    case 'info': return liveToken('--info') ?? ramp.fg;
    case 'success': return liveToken('--success') ?? ramp.fg;
    case 'warning': return liveToken('--warning') ?? ramp.fg;
    case 'error': return liveToken('--error') ?? ramp.fg;
  }
}

// -- The role table ----------------------------------------------------------
//
// Order is meaningful only for documentation; hue spacing runs in HUE_ORDER
// below. Every Monaco scope and every lezer class appears exactly once across
// the table - the tests enforce both.

const TYPE_VARS = ['--syntax-type', '--accent-2', '--info', '--accent', '--text-main'] as const;
const STRING_VARS = ['--syntax-string', '--success', '--accent', '--text-main'] as const;
const KEYWORD_VARS = ['--syntax-keyword', '--accent', '--info', '--text-main'] as const;
const NUMBER_VARS = ['--syntax-number', '--warning', '--text-main'] as const;
const FUNCTION_VARS = ['--syntax-function', '--info', '--accent', '--text-main'] as const;
const TEXT_VARS = ['--text-main', '--text-muted'] as const;

export const SYNTAX_ROLES: readonly SyntaxRoleSpec[] = [
  {
    id: 'keyword',
    label: 'Keyword',
    vars: KEYWORD_VARS,
    fallback: 'accent',
    minContrast: CONTRAST_CODE,
    saturate: 0.72,
    monaco: ['keyword', 'keyword.control', 'keyword.declaration', 'keyword.json', 'storage', 'storage.type', 'storage.modifier'],
    lezer: ['tok-keyword', 'tok-moduleKeyword', 'tok-operatorKeyword', 'tok-controlKeyword', 'tok-definitionKeyword', 'tok-self'],
  },
  {
    id: 'string',
    label: 'String',
    vars: STRING_VARS,
    fallback: 'success',
    minContrast: CONTRAST_CODE,
    saturate: 0.72,
    monaco: ['string', 'string.quote', 'string.value', 'string.html', 'string.xml', 'attribute.value'],
    lezer: ['tok-string', 'tok-docString', 'tok-character', 'tok-attributeValue', 'tok-color'],
  },
  {
    id: 'number',
    label: 'Number',
    vars: NUMBER_VARS,
    fallback: 'warning',
    minContrast: CONTRAST_CODE,
    saturate: 0.74,
    monaco: ['number', 'number.hex', 'number.float', 'number.binary', 'number.octal'],
    lezer: ['tok-number', 'tok-integer', 'tok-float', 'tok-unit'],
  },
  {
    id: 'constant',
    label: 'Boolean / constant',
    vars: ['--syntax-number', '--warning', '--accent', '--text-main'],
    fallback: 'warning',
    minContrast: CONTRAST_CODE,
    saturate: 0.7,
    monaco: ['constant', 'constant.language', 'constant.character', 'constant.other'],
    lezer: ['tok-bool', 'tok-null', 'tok-literal', 'tok-constant', 'tok-atom', 'tok-changed'],
  },
  {
    id: 'comment',
    label: 'Comment',
    vars: ['--syntax-comment', '--text-dim', '--text-muted', '--text-main'],
    fallback: 'muted',
    minContrast: CONTRAST_COMMENT,
    saturate: 0,
    italic: true,
    monaco: ['comment', 'comment.doc', 'comment.line', 'comment.block'],
    lezer: [
      'tok-comment',
      'tok-lineComment',
      'tok-blockComment',
      'tok-docComment',
      'tok-meta',
      'tok-documentMeta',
      'tok-processingInstruction',
      'tok-annotation',
    ],
  },
  {
    id: 'function',
    label: 'Function',
    vars: FUNCTION_VARS,
    fallback: 'info',
    minContrast: CONTRAST_CODE,
    saturate: 0.68,
    monaco: ['function', 'entity.name.function', 'support.function', 'builtin', 'variable.function', 'entity.name.function.member'],
    lezer: ['tok-function', 'tok-standard'],
  },
  {
    id: 'type',
    label: 'Type / class',
    vars: TYPE_VARS,
    fallback: 'accent2',
    minContrast: CONTRAST_CODE,
    saturate: 0.6,
    monaco: [
      'type',
      'type.identifier',
      'typeParameter',
      'entity.name.type',
      'entity.name.class',
      'entity.name.namespace',
      'class',
      'interface',
      'struct',
      'enum',
      'namespace',
      'support.type',
      'support.class',
    ],
    lezer: ['tok-typeName', 'tok-className', 'tok-namespace', 'tok-labelName', 'tok-macroName'],
  },
  {
    id: 'variable',
    label: 'Variable',
    vars: TEXT_VARS,
    fallback: 'fg',
    minContrast: CONTRAST_CODE,
    saturate: 0,
    monaco: ['variable', 'variable.name', 'variable.other', 'identifier', 'name'],
    lezer: ['tok-variableName', 'tok-name'],
  },
  {
    id: 'parameter',
    label: 'Parameter',
    vars: ['--sem-parameter', '--text-main', '--info'],
    fallback: 'fg',
    minContrast: CONTRAST_CODE,
    saturate: 0.42,
    monaco: ['parameter', 'variable.parameter'],
    lezer: [],
  },
  {
    id: 'property',
    label: 'Property',
    vars: ['--sem-property', '--text-main', '--success'],
    fallback: 'fg',
    minContrast: CONTRAST_CODE,
    saturate: 0.42,
    monaco: ['property', 'variable.property', 'member', 'field', 'string.key'],
    lezer: ['tok-propertyName'],
  },
  {
    id: 'operator',
    label: 'Operator',
    vars: ['--sem-operator', '--text-muted', '--text-main'],
    fallback: 'muted',
    minContrast: CONTRAST_CODE,
    saturate: 0.24,
    monaco: ['operator', 'keyword.operator', 'delimiter.operator'],
    lezer: [
      'tok-operator',
      'tok-derefOperator',
      'tok-arithmeticOperator',
      'tok-logicOperator',
      'tok-bitwiseOperator',
      'tok-compareOperator',
      'tok-updateOperator',
      'tok-definitionOperator',
      'tok-typeOperator',
      'tok-controlOperator',
    ],
  },
  {
    id: 'punctuation',
    label: 'Punctuation',
    vars: ['--text-dim', '--text-muted', '--text-main'],
    fallback: 'muted',
    minContrast: CONTRAST_CODE,
    saturate: 0,
    monaco: ['delimiter', 'delimiter.bracket', 'delimiter.parenthesis', 'delimiter.curly', 'delimiter.square', 'delimiter.html', 'punctuation'],
    lezer: [
      'tok-punctuation',
      'tok-separator',
      'tok-bracket',
      'tok-angleBracket',
      'tok-squareBracket',
      'tok-paren',
      'tok-brace',
      'tok-comma',
      'tok-delimiter',
      'tok-content',
    ],
  },
  {
    id: 'tag',
    label: 'Tag',
    vars: ['--accent', '--syntax-type', '--accent-2', '--info'],
    fallback: 'accent2',
    minContrast: CONTRAST_CODE,
    saturate: 0.62,
    monaco: ['tag', 'entity.name.tag', 'tag.html'],
    lezer: ['tok-tagName'],
  },
  {
    id: 'attribute',
    label: 'Attribute',
    vars: ['--info', '--accent', '--text-main'],
    fallback: 'info',
    minContrast: CONTRAST_CODE,
    saturate: 0.5,
    monaco: ['attribute.name'],
    lezer: ['tok-attributeName', 'tok-url', 'tok-link'],
  },
  {
    id: 'regexp',
    label: 'Regexp',
    vars: STRING_VARS,
    fallback: 'success',
    minContrast: CONTRAST_CODE,
    saturate: 0.64,
    monaco: ['regexp', 'string.regexp'],
    lezer: ['tok-regexp', 'tok-special'],
  },
  {
    id: 'escape',
    label: 'Escape',
    vars: ['--syntax-string', '--warning', '--text-main'],
    fallback: 'warning',
    minContrast: CONTRAST_CODE,
    saturate: 0.6,
    monaco: ['string.escape'],
    lezer: ['tok-escape'],
  },
  {
    id: 'invalid',
    label: 'Invalid / error',
    vars: ['--error'],
    fallback: 'error',
    minContrast: CONTRAST_DECORATION,
    saturate: 0.5,
    monaco: ['invalid', 'invalid.illegal'],
    lezer: ['tok-invalid'],
  },
  {
    id: 'diff-added',
    label: 'Diff added',
    vars: ['--success'],
    fallback: 'success',
    minContrast: CONTRAST_DECORATION,
    saturate: 0.5,
    monaco: ['markup.inserted', 'diff.inserted', 'inserted'],
    lezer: ['tok-inserted'],
  },
  {
    id: 'diff-removed',
    label: 'Diff removed',
    vars: ['--error'],
    fallback: 'error',
    minContrast: CONTRAST_DECORATION,
    saturate: 0.5,
    monaco: ['markup.deleted', 'diff.deleted', 'deleted'],
    lezer: ['tok-deleted'],
  },
];

const ROLE_BY_ID = new Map<SyntaxRole, SyntaxRoleSpec>(SYNTAX_ROLES.map((role) => [role.id, role]));

/** Lookup for callers that only have a role id. */
export function syntaxRoleSpec(role: SyntaxRole): SyntaxRoleSpec {
  const spec = ROLE_BY_ID.get(role);
  if (!spec) throw new Error(`unknown syntax role: ${role}`);
  return spec;
}

/**
 * The order hue spacing runs in: the roles a reader distinguishes first keep
 * their theme hue, later roles yield.
 */
const HUE_ORDER: readonly SyntaxRole[] = [
  'keyword',
  'string',
  'function',
  'type',
  'number',
  'constant',
  'tag',
  'attribute',
  'regexp',
  'escape',
  'parameter',
  'property',
  'operator',
  'invalid',
  'diff-added',
  'diff-removed',
  'comment',
  'punctuation',
  'variable',
];

// -- Colour maths ------------------------------------------------------------
// Also used by monacoSetup for the editor chrome, so the editor's own colours
// and the syntax palette normalise a colour the same way.

const HEX_RE = /^#[0-9a-f]{6}$/i;

export function rgbToHex(r: number, g: number, b: number): string {
  const clamp = (c: number) => Math.round(Math.min(255, Math.max(0, c))).toString(16).padStart(2, '0');
  return `#${clamp(r)}${clamp(g)}${clamp(b)}`;
}

export function hexToRgb(hex: string): { r: number; g: number; b: number } | null {
  const m = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!m) return null;
  const v = parseInt(m[1], 16);
  return { r: (v >> 16) & 0xff, g: (v >> 8) & 0xff, b: v & 0xff };
}

export function hexToHsl(hex: string): { h: number; s: number; l: number } {
  const { r, g, b } = hexToRgb(hex) ?? { r: 0, g: 0, b: 0 };
  const rn = r / 255, gn = g / 255, bn = b / 255;
  const max = Math.max(rn, gn, bn), min = Math.min(rn, gn, bn);
  const l = (max + min) / 2;
  if (max === min) return { h: 0, s: 0, l };
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  const hue = max === rn ? (gn - bn) / d + (gn < bn ? 6 : 0) : max === gn ? (bn - rn) / d + 2 : (rn - gn) / d + 4;
  return { h: hue * 60, s, l };
}

export function hslToHex(h: number, s: number, l: number): string {
  h = ((h % 360) + 360) % 360;
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = l - c / 2;
  const rgb: [number, number, number] =
    h < 60 ? [c, x, 0]
      : h < 120 ? [x, c, 0]
      : h < 180 ? [0, c, x]
      : h < 240 ? [0, x, c]
      : h < 300 ? [x, 0, c]
      : [c, 0, x];
  const [r, g, b] = rgb;
  return rgbToHex(Math.round((r + m) * 255), Math.round((g + m) * 255), Math.round((b + m) * 255));
}

export function luminance(hex: string): number {
  const { r, g, b } = hexToRgb(hex) ?? { r: 0, g: 0, b: 0 };
  const lin = (c: number) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

export function contrastRatio(fg: string, bg: string): number {
  const l1 = luminance(fg), l2 = luminance(bg);
  const [hi, lo] = l1 > l2 ? [l1, l2] : [l2, l1];
  return (hi + 0.05) / (lo + 0.05);
}

/** Lift/darken `hex` in lightness until it clears `minRatio` against `bgHex`. */
export function ensureContrast(hex: string, bgHex: string, minRatio: number): string {
  if (!HEX_RE.test(hex) || contrastRatio(hex, bgHex) >= minRatio) return hex;
  const { h, s } = hexToHsl(hex);
  const darkBg = luminance(bgHex) < 0.4;
  let l = hexToHsl(hex).l;
  const step = darkBg ? 0.035 : -0.035;
  for (let i = 0; i < 40; i++) {
    l = Math.min(0.96, Math.max(0.06, l + step));
    const sat = Math.max(0.08, s * (darkBg ? 1 : 1 - i * 0.02));
    const cand = hslToHex(h, sat, l);
    if (contrastRatio(cand, bgHex) >= minRatio) return cand;
  }
  return hex;
}

/**
 * Vibrant variant of a theme token colour: keeps the theme's hue but forces a
 * saturation floor, then shifts lightness until the WCAG contrast holds.
 * Neutral colours (greys, sat < 0.12) are left untouched so body text and
 * comments stay neutral.
 */
export function vibrantize(hex: string, bgHex: string, minRatio: number, satFloor: number): string {
  if (!HEX_RE.test(hex)) return hex;
  const { h, s: origS, l: origL } = hexToHsl(hex);
  if (origS < 0.12) return hex;
  const s = Math.min(0.92, Math.max(origS * 1.35, satFloor));
  const darkBg = luminance(bgHex) < 0.4;
  let l = darkBg ? Math.max(origL, 0.32) : Math.min(origL, 0.62);
  const step = darkBg ? 0.04 : -0.04;
  for (let i = 0; i < 40; i++) {
    l = Math.min(0.96, Math.max(0.08, l + step));
    const cand = hslToHex(h, s, l);
    if (contrastRatio(cand, bgHex) >= minRatio) return cand;
  }
  return hslToHex(h, s, l);
}

export function parseColorString(color: string): { r: number; g: number; b: number; a: number } | null {
  const m = /rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)(?:\s*,\s*([\d.]+))?\s*\)/.exec(color);
  if (m) return { r: Number(m[1]), g: Number(m[2]), b: Number(m[3]), a: m[4] === undefined ? 1 : Number(m[4]) };
  const srgb = /color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\)/i.exec(color);
  if (srgb) {
    return {
      r: Number(srgb[1]) * 255,
      g: Number(srgb[2]) * 255,
      b: Number(srgb[3]) * 255,
      a: srgb[4] === undefined ? 1 : Number(srgb[4]),
    };
  }
  const hex = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(color);
  if (hex) {
    let h = hex[1];
    if (h.length === 3 || h.length === 4) {
      h = h.split('').map((c) => c + c).join('');
    }
    const v = parseInt(h.slice(0, 6), 16);
    return { r: (v >> 16) & 0xff, g: (v >> 8) & 0xff, b: v & 0xff, a: h.length === 8 ? parseInt(h.slice(6, 8), 16) / 255 : 1 };
  }
  return null;
}

// -- Reading the live theme --------------------------------------------------

/** Read one custom property from the current document's root. */
export function cssVar(name: string): string {
  if (typeof document === 'undefined') return '';
  try {
    return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
  } catch {
    return '';
  }
}

/**
 * Read many custom properties with one computed-style lookup. Theme signatures
 * run on every editor mount, so the per-variable `getComputedStyle` call is
 * the difference between a cheap check and a visible one.
 */
export function readCssVars(names: readonly string[]): string[] {
  if (typeof document === 'undefined') return names.map(() => '');
  try {
    const style = getComputedStyle(document.documentElement);
    return names.map((name) => style.getPropertyValue(name).trim());
  } catch {
    return names.map(() => '');
  }
}

/** Whether the active document is in light mode (`color-scheme: light`). */
export function isLightDocument(): boolean {
  if (typeof document !== 'undefined') {
    const declared = document.documentElement.getAttribute('data-theme-mode');
    if (declared === 'light' || declared === 'dark') return declared === 'light';
  }
  const scheme = cssVar('color-scheme');
  if (scheme) return scheme.includes('light');
  if (typeof document === 'undefined') return false;
  try {
    return getComputedStyle(document.documentElement).colorScheme.includes('light');
  } catch {
    return false;
  }
}

const resolvedColorCache = new Map<string, string>();

/** Drop the colour-normalisation cache. Called whenever the theme changes. */
export function clearResolvedColorCache(): void {
  resolvedColorCache.clear();
}

/**
 * Normalise any CSS colour value to `#rrggbb` in the live document.
 *
 * A value the browser cannot parse is NOT silently resolved to the inherited
 * body colour - that made "this token has no colour" indistinguishable from
 * "this token is white". The fallback is used instead.
 */
export function resolveColor(cssValue: string, fallback?: string): string {
  const hit = resolvedColorCache.get(cssValue);
  if (hit !== undefined) return hit;
  let resolved = '';
  try {
    if (typeof document !== 'undefined') {
      const el = document.createElement('div');
      el.style.color = cssValue;
      if (el.style.color) {
        document.body.appendChild(el);
        const computed = getComputedStyle(el).color;
        document.body.removeChild(el);
        const parsed = parseColorString(computed);
        if (parsed && parsed.a > 0) {
          if (parsed.a < 1) {
            const bgParsed = parseColorString(resolveColor(cssVar('--bg-base'), neutralHex('bg')));
            resolved = bgParsed
              ? rgbToHex(
                  parsed.r * parsed.a + bgParsed.r * (1 - parsed.a),
                  parsed.g * parsed.a + bgParsed.g * (1 - parsed.a),
                  parsed.b * parsed.a + bgParsed.b * (1 - parsed.a),
                )
              : rgbToHex(parsed.r, parsed.g, parsed.b);
          } else {
            resolved = rgbToHex(parsed.r, parsed.g, parsed.b);
          }
        }
      }
    }
  } catch {
    resolved = '';
  }
  if (!HEX_RE.test(resolved)) {
    resolved = fallback !== undefined && HEX_RE.test(fallback) ? fallback : neutralHex('fg');
  }
  resolvedColorCache.set(cssValue, resolved);
  return resolved;
}

// -- Building one palette ----------------------------------------------------

const CHROMATIC_MIN_SATURATION = 0.2;
const HUE_MIN_SEPARATION = 18;
const HUE_MAX_ROTATION = 48;
const HUE_STEP = 8;
const MAX_DARK_SATURATION = 0.82;
const MAX_LIGHT_SATURATION = 0.78;
/** Glare cap: a near-white "vibrant" token is just a bright smudge. */
const MAX_DARK_LIGHTNESS = 0.82;
const MAX_LIGHT_LIGHTNESS = 0.7;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function hueDistance(a: number, b: number): number {
  const d = Math.abs(a - b) % 360;
  return d > 180 ? 360 - d : d;
}

function nearestFreeHue(hue: number, placed: readonly number[]): number {
  const minDistance = (candidate: number) =>
    placed.reduce((min, other) => Math.min(min, hueDistance(candidate, other)), 360);
  if (minDistance(hue) >= HUE_MIN_SEPARATION) return hue;
  let best = hue;
  let bestScore = minDistance(hue);
  for (let delta = HUE_STEP; delta <= HUE_MAX_ROTATION; delta += HUE_STEP) {
    for (const direction of [1, -1]) {
      const candidate = ((hue + direction * delta) % 360 + 360) % 360;
      const score = minDistance(candidate);
      if (score > bestScore) {
        best = candidate;
        bestScore = score;
      }
      if (score >= HUE_MIN_SEPARATION) return candidate;
    }
  }
  return best;
}

/** Enforce a contrast floor against every background the colour is used on. */
function ensureContrastOnAll(color: string, backgrounds: readonly string[], minRatio: number): string {
  let out = color;
  for (let round = 0; round < 3; round++) {
    let changed = false;
    for (const bg of backgrounds) {
      const next = ensureContrast(out, bg, minRatio);
      if (next !== out) {
        out = next;
        changed = true;
      }
    }
    if (!changed) break;
  }
  return out;
}

function baseColor(spec: SyntaxRoleSpec, input: SyntaxPaletteInput): string {
  for (const name of spec.vars) {
    const token = input.getToken(name);
    if (token && HEX_RE.test(token)) return token;
  }
  return neutralHex(spec.fallback, input.isDark);
}

const paletteCache = new Map<string, SyntaxPalette>();
const PALETTE_CACHE_MAX = 64;

function paletteSignature(input: SyntaxPaletteInput): string {
  return `${input.themeKey}\u0000${input.background}\u0000${input.surface ?? input.background}\u0000${input.isDark ? 'dark' : 'light'}`;
}

/**
 * Build (or return the memoised) palette for one theme state.
 *
 * Memoised on the caller's `themeKey` plus the two backgrounds and the mode, so
 * a theme observer that fires twice for one change costs one hash lookup, and
 * the same palette object is shared by Monaco and the chat CSS layer.
 */
export function buildSyntaxPalette(input: SyntaxPaletteInput): SyntaxPalette {
  const key = paletteSignature(input);
  const cached = paletteCache.get(key);
  if (cached) return cached;

  const backgrounds = [...new Set([input.background, input.surface ?? input.background])];
  const entries = {} as Record<SyntaxRole, SyntaxPaletteEntry>;
  const placedHues: number[] = [];

  for (const role of HUE_ORDER) {
    const spec = syntaxRoleSpec(role);
    const base = baseColor(spec, input);
    let color = spec.saturate > 0
      ? vibrantize(base, input.background, spec.minContrast, spec.saturate)
      : base;
    color = ensureContrastOnAll(color, backgrounds, spec.minContrast);

    const hsl = hexToHsl(color);
    // Roles that are deliberately neutral (`saturate: 0`) keep the theme's tone
    // verbatim: body text, comments and punctuation must not acquire a hue just
    // to satisfy a spacing rule.
    if (spec.saturate > 0 && hsl.s >= CHROMATIC_MIN_SATURATION) {
      const maxSaturation = input.isDark ? MAX_DARK_SATURATION : MAX_LIGHT_SATURATION;
      const maxLightness = input.isDark ? MAX_DARK_LIGHTNESS : MAX_LIGHT_LIGHTNESS;
      const saturation = clamp(hsl.s, 0, maxSaturation);
      const lightness = Math.min(hsl.l, maxLightness);
      const hue = nearestFreeHue(hsl.h, placedHues);
      if (hue !== hsl.h || saturation !== hsl.s || lightness !== hsl.l) {
        color = ensureContrastOnAll(hslToHex(hue, saturation, lightness), backgrounds, spec.minContrast);
      }
      placedHues.push(hexToHsl(color).h);
    }
    entries[role] = { role, color, italic: spec.italic === true };
  }

  const cssVars: Record<string, string> = {};
  for (const spec of SYNTAX_ROLES) cssVars[`--syn-${spec.id}`] = entries[spec.id].color;

  const palette: SyntaxPalette = {
    themeKey: input.themeKey,
    background: input.background,
    surface: input.surface ?? input.background,
    isDark: input.isDark,
    entries,
    cssVars,
  };
  if (paletteCache.size >= PALETTE_CACHE_MAX) {
    const oldest = paletteCache.keys().next().value;
    if (oldest !== undefined) paletteCache.delete(oldest);
  }
  paletteCache.set(key, palette);
  return palette;
}

/** Forget memoised palettes (tests, or a theme document reset). */
export function resetSyntaxPaletteCache(): void {
  paletteCache.clear();
}

// -- Projections -------------------------------------------------------------

/** Monaco tokenizer rules, one per scope in the role table. */
export function monacoRulesFromPalette(palette: SyntaxPalette): SyntaxThemeRule[] {
  const rules: SyntaxThemeRule[] = [];
  for (const spec of SYNTAX_ROLES) {
    const entry = palette.entries[spec.id];
    for (const token of spec.monaco) {
      const rule: SyntaxThemeRule = { token, foreground: entry.color };
      if (entry.italic) rule.fontStyle = 'italic';
      rules.push(rule);
    }
  }
  return rules;
}

// -- Applying to the chat CSS layer ------------------------------------------
//
// The `--syn-*` properties are the bridge: syntax.css maps every lezer class to
// `var(--syn-<role>)`, and this writes those properties on <html> whenever the
// theme state changes. One MutationObserver watches the theme class/style on
// the root - it never touches React state, so it cannot cause a render loop,
// and the palette memo makes the no-op case a string comparison.

const SYNTAX_SIGNATURE_VARS = [
  '--bg-base',
  '--bg-surface',
  '--bg-panel',
  '--text-main',
  '--text-muted',
  '--text-dim',
  '--text-faint',
  '--accent',
  '--accent-2',
  '--success',
  '--warning',
  '--info',
  '--error',
  '--syntax-comment',
  '--syntax-keyword',
  '--syntax-string',
  '--syntax-number',
  '--syntax-type',
  '--syntax-function',
  '--sem-parameter',
  '--sem-property',
  '--sem-operator',
] as const;

let documentStates = new WeakMap<Document, { signature: string; palette: SyntaxPalette }>();
let chatObservers = new WeakMap<Document, MutationObserver>();
// A WeakMap cannot be walked, so the observers are also kept here - the only
// reason is teardown. Without it `resetChatSyntaxPaletteForTests` "forgot" the
// observers while they stayed attached to documentElement, so every reset left
// one more live observer behind and each later theme mutation ran all of them.
const liveChatObservers = new Set<MutationObserver>();

function documentThemeSignature(doc: Document): string {
  const root = doc.documentElement;
  const themeClass = [...root.classList].find((c) => c.startsWith('theme-')) ?? 'theme-default';
  const read = (name: string) => {
    try {
      return doc.defaultView?.getComputedStyle(root).getPropertyValue(name).trim() ?? '';
    } catch {
      return '';
    }
  };
  const declared = root.getAttribute('data-theme-mode');
  const mode = declared === 'light' || declared === 'dark'
    ? declared
    : (read('color-scheme') || '').includes('light') ? 'light' : 'dark';
  return `${themeClass}:${mode}:${SYNTAX_SIGNATURE_VARS.map((name) => `${name}=${read(name)}`).join('|')}`;
}

/**
 * Compute the palette for the live theme and publish it as `--syn-*` on the
 * document root. Returns the palette (or null outside a document).
 */
export function applySyntaxPaletteToDocument(doc: Document = document): SyntaxPalette | null {
  if (!doc?.documentElement) return null;
  const root = doc.documentElement;
  const signature = documentThemeSignature(doc);
  const previous = documentStates.get(doc);
  if (previous?.signature === signature) return previous.palette;

  const read = (name: string) => {
    try {
      return doc.defaultView?.getComputedStyle(root).getPropertyValue(name).trim() ?? '';
    } catch {
      return '';
    }
  };
  const declaredMode = root.getAttribute('data-theme-mode');
  const isDark = declaredMode === 'dark'
    ? true
    : declaredMode === 'light'
      ? false
      : !(read('color-scheme') || '').includes('light');

  clearResolvedColorCache();

  const background = resolveColor(read('--bg-base'), neutralHex('bg', isDark));
  const surface = resolveColor(read('--bg-surface'), background);
  const getToken = (name: string): string | undefined => {
    const raw = read(name);
    if (!raw) return undefined;
    const hex = resolveColor(raw, '');
    return HEX_RE.test(hex) ? hex : undefined;
  };

  const palette = buildSyntaxPalette({
    themeKey: signature,
    background,
    surface,
    isDark,
    getToken,
  });
  for (const [name, value] of Object.entries(palette.cssVars)) {
    root.style.setProperty(name, value);
  }
  documentStates.set(doc, { signature, palette });
  return palette;
}

/**
 * Install the chat palette once per document: apply now, then follow theme
 * class/style mutations. Idempotent; safe to call from every code block.
 */
export function ensureChatSyntaxPalette(doc: Document = document): void {
  applySyntaxPaletteToDocument(doc);
  if (chatObservers.has(doc) || typeof MutationObserver === 'undefined' || !doc?.documentElement) return;
  const observer = new MutationObserver(() => {
    applySyntaxPaletteToDocument(doc);
  });
  observer.observe(doc.documentElement, {
    attributes: true,
    attributeFilter: ['class', 'style', 'data-theme-mode'],
  });
  chatObservers.set(doc, observer);
  liveChatObservers.add(observer);
}

/** Disconnect the observers and forget the last applications (tests only). */
export function resetChatSyntaxPaletteForTests(): void {
  for (const observer of liveChatObservers) observer.disconnect();
  liveChatObservers.clear();
  documentStates = new WeakMap();
  chatObservers = new WeakMap();
  clearResolvedColorCache();
  paletteCache.clear();
}
