export interface ThemeSwatchOption {
  value: string;
  label: string;
  /** Theme colours, most meaningful first (accent, deep, base, surface). */
  swatch: string[];
  mode?: "dark" | "light";
}

/**
 * The one swatch renderer shared by the command-palette theme gallery and the
 * settings theme dropdown. Colours are live theme values supplied by the
 * caller - never literals - and the row is decorative, so the option label is
 * the only thing announced.
 */
export function ThemeSwatches({
  colors,
  size = 10,
  max = 4,
  className,
}: {
  colors: string[];
  size?: number;
  max?: number;
  className?: string;
}) {
  return (
    <span className={["haru-theme-swatches", className].filter(Boolean).join(" ")} aria-hidden="true">
      {colors.slice(0, max).map((color, index) => (
        <span
          key={`${color}-${index}`}
          className="haru-theme-swatch"
          style={{ width: size, height: size, background: color }}
        />
      ))}
    </span>
  );
}
