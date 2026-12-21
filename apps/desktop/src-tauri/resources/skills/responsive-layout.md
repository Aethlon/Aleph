---
name: responsive-layout
description: Use when making layouts responsive, adapting an existing page to mobile, or setting up breakpoints and container queries. Activates when mobile, tablet, responsive, or breakpoints are mentioned.
user-invocable: true
---

# responsive-layout

Builds mobile-first layouts that work on every viewport without surprise breakage.

1. Design mobile-first: write the single-column base styles first, then layer on larger viewport enhancements.
2. Prefer container queries over media queries where a component needs to adapt to its own container rather than the viewport.
3. Use the project's design-system breakpoint conventions; do not invent ad-hoc breakpoint values.
4. Keep touch targets at least 44px (36px minimum for dense lists) with adequate spacing between them.
5. Use a collapse pattern for navigation (hamburger, top bar, or drawer) and define the exact breakpoint where it switches.
6. Make tables, code blocks, and forms scroll or reflow gracefully instead of breaking the layout at small widths.
7. Test the layout at the project's agreed breakpoints (typically 360, 768, 1024, 1280, 1536) before finishing.

## What this skill does not do

This skill does not define the design tokens or spacing grid (see design-system), does not handle visual accessibility (see accessibility), and does not build the page narrative (see landing-page).
