---
name: accessibility
description: Use when building accessible UI, fixing a11y issues, or before shipping any UI change. Activates when accessibility, ARIA, keyboard navigation, contrast, or screen readers are mentioned.
user-invocable: true
---

# accessibility

Makes UI usable by everyone: keyboard, screen reader, and low-vision users.

1. Ensure every interactive element is reachable and operable with the keyboard alone, with a visible focus indicator on focus-visible.
2. Use semantic HTML first; add ARIA roles only where the native semantics do not cover the pattern.
3. Keep color contrast at least 4.5:1 for body text and 3:1 for large text and UI components.
4. Provide meaningful alt text for informative images and empty alt for decorative ones.
5. Honor prefers-reduced-motion: disable or shrink non-essential animation.
6. Give form fields labels, error messages linked via aria-describedby, and clear focus states.
7. Use landmarks (header, nav, main, footer) and a logical heading order.
8. Run an automated scan (axe or equivalent) and fix every critical and serious issue found.

## What this skill does not do

This skill does not restyle the app or change its design language (see design-system), does not define the responsive behavior (see responsive-layout), and does not make performance tradeoffs without verifying them (see web-performance).
