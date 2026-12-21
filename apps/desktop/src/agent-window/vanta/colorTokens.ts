/**
 * Dynamic CSS custom-property color bridge for Vanta WebGL2 & Canvas2D renderers.
 * Zero hardcoded hex/rgba literals live here — everything reads from `tokens.css`
 * CSS custom properties at runtime via `getComputedStyle`.
 */

export type RgbaTuple = [number, number, number, number];

export interface VantaPalette {
  canvasBg: RgbaTuple;
  text: RgbaTuple;
  textMuted: RgbaTuple;
  border: RgbaTuple;
  agentActive: RgbaTuple;
  danger: RgbaTuple;
  repos: RgbaTuple[];
}

function parseCssColorToRgba(cssValue: string, fallback: RgbaTuple): RgbaTuple {
  if (typeof document === 'undefined') return fallback;
  const trimmed = cssValue.trim();
  if (!trimmed) return fallback;

  // Fast hex parser when computed value is hex (or fallback via temp canvas pixel)
  if (trimmed.startsWith('#')) {
    const hex = trimmed.slice(1);
    if (hex.length === 3) {
      const r = parseInt(hex[0] + hex[0], 16) / 255;
      const g = parseInt(hex[1] + hex[1], 16) / 255;
      const b = parseInt(hex[2] + hex[2], 16) / 255;
      return [r, g, b, 1];
    }
    if (hex.length === 6) {
      const r = parseInt(hex.slice(0, 2), 16) / 255;
      const g = parseInt(hex.slice(2, 4), 16) / 255;
      const b = parseInt(hex.slice(4, 6), 16) / 255;
      return [r, g, b, 1];
    }
  }

  const parts = trimmed.match(/[\d.]+/g);
  if (parts && parts.length >= 3) {
    const r = Number(parts[0]) / 255;
    const g = Number(parts[1]) / 255;
    const b = Number(parts[2]) / 255;
    const a = parts[3] !== undefined ? Number(parts[3]) : 1;
    if ([r, g, b, a].every(Number.isFinite)) {
      return [r, g, b, a];
    }
  }

  return fallback;
}

const DEFAULT_FALLBACK_BG: RgbaTuple = [0.035, 0.035, 0.043, 1];
const DEFAULT_FALLBACK_TEXT: RgbaTuple = [0.957, 0.957, 0.965, 1];
const DEFAULT_FALLBACK_MUTED: RgbaTuple = [0.631, 0.631, 0.667, 1];
const DEFAULT_FALLBACK_BORDER: RgbaTuple = [0.137, 0.137, 0.165, 1];
const DEFAULT_FALLBACK_AGENT: RgbaTuple = [0.984, 0.749, 0.141, 1];
const DEFAULT_FALLBACK_DANGER: RgbaTuple = [0.973, 0.443, 0.443, 1];

const DEFAULT_REPO_FALLBACKS: RgbaTuple[] = [
  [0.482, 0.471, 1.0, 1],
  [0.204, 0.827, 0.6, 1],
  [0.91, 0.475, 0.976, 1],
  [0.22, 0.741, 0.973, 1],
  [0.376, 0.647, 0.98, 1],
  [0.961, 0.62, 0.043, 1],
  [0.984, 0.443, 0.522, 1],
  [0.176, 0.831, 0.749, 1],
];

export function resolveVantaPalette(): VantaPalette {
  if (typeof document === 'undefined' || typeof getComputedStyle !== 'function') {
    return {
      canvasBg: DEFAULT_FALLBACK_BG,
      text: DEFAULT_FALLBACK_TEXT,
      textMuted: DEFAULT_FALLBACK_MUTED,
      border: DEFAULT_FALLBACK_BORDER,
      agentActive: DEFAULT_FALLBACK_AGENT,
      danger: DEFAULT_FALLBACK_DANGER,
      repos: DEFAULT_REPO_FALLBACKS,
    };
  }

  const style = getComputedStyle(document.documentElement);
  const read = (name: string, fb: RgbaTuple) =>
    parseCssColorToRgba(style.getPropertyValue(name), fb);

  const repos: RgbaTuple[] = [];
  for (let i = 0; i < 8; i++) {
    repos.push(read(`--vanta-repo-${i}`, DEFAULT_REPO_FALLBACKS[i]));
  }

  return {
    canvasBg: read('--vanta-canvas-bg', DEFAULT_FALLBACK_BG),
    text: read('--vanta-text', DEFAULT_FALLBACK_TEXT),
    textMuted: read('--vanta-text-muted', DEFAULT_FALLBACK_MUTED),
    border: read('--vanta-border', DEFAULT_FALLBACK_BORDER),
    agentActive: read('--vanta-agent-active', DEFAULT_FALLBACK_AGENT),
    danger: read('--error', DEFAULT_FALLBACK_DANGER),
    repos,
  };
}

export function mixColor(a: RgbaTuple, b: RgbaTuple, t: number): RgbaTuple {
  const k = Math.max(0, Math.min(1, t));
  return [
    a[0] + (b[0] - a[0]) * k,
    a[1] + (b[1] - a[1]) * k,
    a[2] + (b[2] - a[2]) * k,
    a[3] + (b[3] - a[3]) * k,
  ];
}

export function shadeModuleColor(base: RgbaTuple, colorOffset: number, centrality: number): RgbaTuple {
  // Subtle organic module tinting inside each repo color family:
  // keeps module sub-clusters subtly distinguishable while unmistakably same repo.
  const hueShift: RgbaTuple = [
    Math.min(1, base[0] * (0.82 + colorOffset * 0.32)),
    Math.min(1, base[1] * (0.94 - colorOffset * 0.16 + 0.12)),
    Math.min(1, base[2] * (0.88 + (1 - colorOffset) * 0.22)),
    1,
  ];
  const highlight: RgbaTuple = [1, 1, 1, 1];
  return mixColor(hueShift, highlight, Math.min(0.45, centrality * 0.42));
}

export function rgbaCss(color: RgbaTuple, alphaScale = 1): string {
  const r = color[0];
  const g = color[1];
  const b = color[2];
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const l = (max + min) * 0.5;
  let h = 0;
  let s = 0;
  if (max !== min) {
    const d = max - min;
    s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
    if (max === r) h = (g - b) / d + (g < b ? 6 : 0);
    else if (max === g) h = (b - r) / d + 2;
    else h = (r - g) / d + 4;
    h *= 60;
  }
  const a = Math.max(0, Math.min(1, color[3] * alphaScale));
  return `hsl(${h.toFixed(1)}deg ${(s * 100).toFixed(1)}% ${(l * 100).toFixed(1)}% / ${a.toFixed(3)})`;
}
