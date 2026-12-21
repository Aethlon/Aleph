# Missing `@haru/ui` inventory

There are no `missing` names in `registry.ts` right now: every primitive and
pattern the inventory tracks has an implementation in this package. Names are
never created as empty stubs - an empty component is worse than an honest gap -
so if a future name has no implementation it is listed here instead of being
stubbed.

The machine-readable source is `registry.ts` (`status: 'missing'`).

| Name | Kind | Upstream | Why it is not here yet |
|---|---|---|---|
| — | — | — | none |

## Aliases (not missing)

These names resolve to an existing entry, so they are deliberately absent as
files: `Dialog → Modal`, `Sheet → Drawer`, `Toggle → ToggleButton`,
`Command → CommandMenu`, `Range → Slider`, `Sonner → Toaster`,
`Breadcrumb → Breadcrumbs`.
