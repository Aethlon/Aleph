/**
 * Icon surface for `@haru/ui`.
 *
 * HARU standardises on `@phosphor-icons/react`; this barrel re-exports the
 * app's adapter so package code has one stable import. Stroke widths are
 * design constants, not colours, and sizes resolve through the token scale.
 */
export { PhosphorIcon } from '../../../components/PhosphorIcon';

export const ICON_STROKE = {
  thin: 1.5,
  regular: 1.75,
  bold: 2,
} as const;

export type IconSize = 'xs' | 'sm' | 'md' | 'lg';

export const ICON_SIZE_TOKEN: Record<IconSize, string> = {
  xs: 'var(--icon-xs)',
  sm: 'var(--icon-sm)',
  md: 'var(--icon-md)',
  lg: 'var(--icon-lg)',
};
