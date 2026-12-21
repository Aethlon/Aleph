# Motion inventory gaps

`registry.ts` is the source of truth. An effect is `exists` when it is a real
primitive in this package, `alias` when a real implementation already lives
elsewhere, and `missing` when nothing implements it yet.

## Not implemented as package primitives

| Effect | Status | Where it is today | Why |
|---|---|---|---|
| `ProgressDots` | alias | `primitives/Loader.tsx` (`variant="dots"`) | Kept as a thin backward-compatible wrapper; migrate call sites to `Loader`. |
| `LatticeLoader` | alias | `primitives/Loader.tsx` (`variant="lattice"`) | Kept as a thin backward-compatible wrapper; migrate call sites to `Loader`. |
| `Shimmer` | alias | `components/agentic/Shimmer.tsx` + `.haru-shimmer` in `styles/workspace.css` | A working shimmer already exists; migrating it would touch the agentic layer, which this change does not own. |
| `Pulse` | alias | `styles/progress-dots.css` (`haru-dot-pulse`, 1200ms) | The running pulse is a CSS keyframe on `Loader` dots; a second React loop would duplicate it. |

## No `missing` entries

Every other canonical effect in `registry.ts` is implemented in this package.
`SelectionHighlight` exists as a declarative primitive (caller supplies the
rectangle) but has no consumer yet; adopt it when a range-selection surface
needs an animated wash.

Keep this file in sync with `registry.ts` whenever an effect moves.
