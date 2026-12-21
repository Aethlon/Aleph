# Frontend packages

Logical, reusable packages for the HARU frontend. There is no separate npm
package or build step yet: each folder is imported relatively from
`apps/desktop/src` (no `@/` alias), and physical workspace extraction happens later
(see `ARCHITECTURE.md`).

## Packages staged today

| Package | Owns |
|---|---|
| `ui/` | Design tokens extension, primitives re-export, and token-only patterns. |
| `motion/` | Canonical durations, easings, springs, variants and motion primitives. |
| `workbench/` | Shared shell infrastructure: layout vocabulary and presets, surface registry, layout persistence, top bar and navigation frames. |

Future packages (`agent-ui`, `editor`, `explorer`, `terminal`, `review`,
`canvas`, `intelligence`, `markdown`, `settings`, `commands`, `contracts`,
`transport`, `testing`) are listed in `ARCHITECTURE.md` and are extracted only
when they have a real boundary and at least two consumers.

## Ownership rules

- **Packages never import surfaces.** A package must not import from
  `agent-window/`, `layouts/`, `features/`, or any other surface composition.
  Dependencies point one way: surfaces import packages.
- One owner per concern. Do not duplicate a token, motion constant, layout
  preset or shell frame in a surface.
- Keep packages framework-light where possible: data and contracts first, React
  only where the package genuinely renders UI.
- Do not create a package for organisational symmetry. A new package needs a
  real boundary and either two consumers or a clear ownership reason.
- Every move keeps `npx tsc --noEmit`, lint, the full Vitest suite, the Vite
  production build and the chunk-graph guard green.
