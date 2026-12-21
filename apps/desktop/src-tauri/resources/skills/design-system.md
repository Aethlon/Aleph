---
name: design-system
description: Use when creating or extending a design system, defining design tokens, or when multiple components must share consistent styling. Activates on theming, tokens, colors, spacing, or DESIGN_SYSTEM.md work.
user-invocable: true
---

# design-system

Builds tokens-first design systems so every component shares one source of truth.

1. Check DESIGN_SYSTEM.md and shared memory first — existing tokens win over new ones.
2. Define a 10-step color scale (50–950) for every palette color, including neutrals, and record where each step is used (background, border, text, accent).
3. Define a fluid type scale using clamp() for headings and body text, with minimum, preferred, and maximum sizes and a documented ratio.
4. Define a spacing grid on a 4px base (4, 8, 12, 16, 24, 32, 48, 64) and use only these values for margins, padding, and gaps.
5. Define radii, shadows, and a border system (width, style, color per state) as named tokens.
6. Define a component state matrix covering at minimum: default, hover, active, focus, disabled, error — for every interactive component.
7. Prefer semantic tokens (color-background, color-text-primary) over raw values in component code.
8. Document every token in DESIGN_SYSTEM.md as you create it; update the file when a token changes.

## What this skill does not do

This skill does not design entire pages or layouts (see landing-page and responsive-layout), does not write CSS for individual components unless tokens are involved, and does not restyle a whole app in one pass.
