import './controls.css';

/** Join class names without pulling tailwind-merge into the package. */
export function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ');
}
