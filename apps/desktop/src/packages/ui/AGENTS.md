# AGENTS notes — packages/ui

- Read `docs/UI_STYLE_GUIDE.md` and `README.md` here first.
- `src/packages/ui/tokens/` is the theme source of truth (entry
  `tokens/index.css`). Never duplicate a theme block or redeclare an existing
  token. New semantic names go in `tokens/aliases.css`; new spacing modes go
  in `tokens/density.css`.
- No hex/rgba in this folder. `scripts/ui-audit.mjs` fails the build on any.
- Primitives live in `primitives/`. `components/ui/*` holds re-export shims;
  do not migrate another agent's imports.
- `registry.ts` is the inventory. Missing names belong in `MISSING.md`, never
  as empty component files.
- The root `index.ts` exports patterns plus the pure-data registry only, to
  keep the ADE boot chunk narrow (see `scripts/check-haru-chunk-graph.mjs`).
- Verify with `npx tsc --noEmit`, eslint on changed files, and targeted vitest.
