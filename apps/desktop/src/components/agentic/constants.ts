import { EASE, SPRING } from '../../packages/motion';

export const FONTS = {
  sans: 'var(--font-sans)',
  mono: 'var(--font-mono)',
  dotmatrix: 'var(--font-dotmatrix)',
} as const;

/** Literal font stacks for contexts that cannot resolve CSS vars
    (e.g. canvas ctx.font — var() silently falls back to the default font). */
export const FONT_STACKS = {
  sans: "'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
  mono: "'JetBrains Mono', ui-monospace, monospace",
  dotmatrix: "'DotGothic16', monospace",
} as const;

export const SIZES = {
  navHeight: 84,
  leftPanel: 340,
  rightPanelMin: 320,
  rightPanelMax: 700,
  rightPanelDefault: 480,
  statusHeight: 32,
  inputMaxWidth: 800,
  radiusPanel: '32px',
  radiusInner: '16px',
  radiusPill: '9999px',
} as const;

export const FONT_SIZES = {
  nav: 'var(--font-xl)',       // 24px
  navMono: 'var(--font-2xl)',  // 26px
  inputPlaceholder: 'var(--font-4xl)', // 32px
  inputText: 'var(--font-3xl)', // 28px
  inputToolbar: 'var(--font-md)', // 22px
  pill: 'var(--font-md)',        // 22px
  studioTab: 'var(--font-xl)',   // 24px
  studioHeader: 'var(--font-sm)', // 21px
  studioRow: 'var(--font-md)',   // 22px
  studioMeta: 'var(--font-sm)',  // 21px
  status: 'var(--font-sm)',      // 21px
} as const;

// Motion constants now come from the shared design system. The old names stay
// exported so existing callers keep compiling.
export { EASE, SPRING };

export const easeSmooth = EASE.standard;

/** Legacy long-form transition; deliberately outside the 240ms UI budget. */
export const transitionCinematic = {
  duration: 0.5,
  ease: easeSmooth,
} as const;

/** Legacy long-form transition; deliberately outside the 240ms UI budget. */
export const transitionPanel = {
  duration: 0.4,
  ease: easeSmooth,
} as const;

export const springMorph = SPRING.morph;
