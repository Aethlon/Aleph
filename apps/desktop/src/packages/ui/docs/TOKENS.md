# Token contract notes

Entry point: `tokens/index.css`. Import order matters: scale files, then
`foundation.css`, then `aliases.css` and `density.css` (both reference
foundation names), then `themes.css` and `custom-themes.css`.

## Sources of truth

| Concern | File | Rule |
|---|---|---|
| Palette, surfaces, metrics, type scale | `tokens/foundation.css` | The only place a raw value is authored at `:root`. |
| 20 built-in themes | `tokens/themes.css` | Each `.theme-*` block redeclares the whole surface ladder, five text tones and the accent pair. |
| Custom themes | `tokens/custom-themes.css` | Derives from the inline values `applyCustomTheme()` writes. |
| Canonical semantic aliases | `tokens/aliases.css` | Aliases may point at foundation tokens; foundation tokens never point back. |
| Density modes | `tokens/density.css` | New `--density-*` names only; opt-in per component. |
| Theme mode | `tokens/themes.css` + `themes/mode.ts` | `data-theme-mode="dark|light"` on `<html>`, with the class list as fallback. |

## Theme mode contract

Grouped light-only rules are written as:

```css
:is([data-theme-mode='light'], .theme-light, …) { … }
```

`data-theme-mode` wins when present; the class list keeps documents that have
not published the attribute correct. `applyThemeMode(mode)` in
`themes/mode.ts` sets it. Adding a theme needs only `lib/theme/themes.ts` and a
`.theme-*` block in `tokens/themes.css`.

## Density

`data-density="compact" | "default" | "comfortable"` on `<html>` selects a set
of `--density-*` values. Existing components keep their metrics until they
read a density token; the default set mirrors the foundation values.

## Semantic aliases

`--surface-*`, `--ink-*`, `--stroke-*`, `--wash-*` and `--state-*` are
read-only aliases over the existing ladder. They exist so new code can say
what a value means without inventing a second palette. Do not rename the
foundation tokens they point at.
