# Motion

One canonical set of durations, easings, springs, variants and primitives for
HARU's UI. Import from the barrel:

```ts
import { transitions, fadeUp, Fade, useMotionPreference } from '../packages/motion';
```

## Budget

| Token | Value | Use |
|---|---|---|
| `DURATION.fast` | 120ms | hover, press, micro-interactions |
| `DURATION.base` | 180ms | default small-surface transition |
| `DURATION.slow` | 240ms | largest allowed content transition |
| `INDICATOR.pulse` | 1200ms | running-agent pulse only |

Easings live in `EASE`: `standard` (`[0.16, 1, 0.3, 1]`), `snappy`
(`[0.4, 0, 0.2, 1]`) and `exit` (`[0.4, 0, 1, 1]`). The style guide caps UI
motion at 240ms, so do not add a longer content duration here.

Springs (`SPRING.soft`, `snappy`, `morph`, `bouncy`) are for size, position and
layout changes where a fixed duration feels stiff.

## Preference

`MotionProvider` is the single source for reduced motion and the global speed
preference (`crazy` | `smooth` | `none`). `useMotionPreference`,
`useMotionSpeed` and `useMotionScale` read it; `ReducedMotionBoundary` forces
reduced motion for a subtree. Without a provider the hooks fall back to the OS
`prefers-reduced-motion` value and full speed. `scaleTransition` applies the
speed multiplier to a canonical transition.

## Variants

`fade`, `fadeUp`, `fadeDown`, `slideIn`, `slideOut`, `scaleIn`, `collapse`,
`staggerContainer` and `staggerItem`, each using the `hidden` / `visible` /
`exit` state names.

## Primitives

- Containers: `Fade`, `Slide`, `Scale`, `Collapse`, `AnimateHeight`,
  `Presence`, `LayoutTransition`, `SharedIndicator`, `Stagger` / `StaggerItem`.
- Indicators and data: `Loader` (`variant`: `dots` | `lattice` | `progress`),
  `AnimatedNumber`, `AnimatedIcon`. `ProgressDots` and `LatticeLoader` are
  thin wrappers over `Loader` kept for backward compatibility.
- Pointer: `AnimatedCursor`, `CursorTrail`, `SelectionHighlight`.

Every primitive reads the motion preference and drops its transition when
reduced motion is on. `ProgressDots` and `LatticeLoader` moved here from
`components/agentic`; the old paths are re-export shims.

`registry.ts` is the canonical inventory (name → file → `exists` / `alias` /
`missing`); `MISSING.md` records the effects that are only aliased today.

## Adding motion

Reuse a token or variant first. If a new pattern is genuinely needed, add it
here and consolidate the call sites - do not keep a local easing array in the
component.
