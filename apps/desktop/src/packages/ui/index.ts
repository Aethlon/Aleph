/**
 * `@haru/ui` logical module.
 *
 * The theme source of truth is `tokens/` (entry `tokens/index.css`): the
 * foundation, semantic aliases, density contract, the 20 built-in palettes,
 * the custom-theme derivation and the scale files. Patterns are token-only
 * layout components. Primitives live in `primitives/`; `components/ui/*`
 * keeps compatibility shims at the old paths.
 *
 * The root index deliberately exports patterns plus the pure-data registry
 * only: importing it from the ADE must not drag the entire primitive surface
 * (Monaco-adjacent editors, Radix wrappers) into the agent entry chunk.
 * Import primitives from `packages/ui/primitives` when you actually need them.
 */
export * from './patterns';
export * from './registry';
