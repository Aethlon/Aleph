# Package structure

```
tokens/      CSS theme contract (imported via tokens/index.css)
themes/      theme-mode attribute helper (data-theme-mode)
primitives/  canonical primitive implementations
patterns/    composed, token-only patterns
icons/       Phosphor adapter re-export + stroke/size constants
registry.ts  inventory of every tracked name and its status
MISSING.md   names with no implementation, plus aliases
docs/        this file and TOKENS.md
```

## Compatibility

`apps/desktop/src/components/ui/*` contains one-line shims:

```ts
export * from '../../packages/ui/primitives/Button';
```

They exist so the ~1,100 existing call sites keep compiling while imports
migrate surface by surface. Do not edit a shim's consumers from this package.

## Boundaries

- `packages/ui` never imports a surface (ADE, IDE, settings).
- Patterns may import primitives; primitives never import patterns except
  `Kbd`, which is a token-only leaf.
- `registry.ts` imports nothing: it is data the ADE can read cheaply.
