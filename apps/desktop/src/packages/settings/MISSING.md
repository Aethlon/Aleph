# @haru/settings - missing / still duplicated

The shell, search, sidebar, page, tab registry, nav model and shared control kit
are canonical here. What is not done yet:

## Still in the app

- **Tab bodies stay in `components/settings/tabs/`.** They are registered behind
  `registry.ts` entries; moving 17 tab implementations at once would be a
  big-bang move with no boundary gain. Each entry records its file and status.
- **`components/settings/layout/*.css`, `settings.css` and the per-tab CSS stay.**
  CSS extraction follows the component that owns the markup.
- **Provider cards, `ThemePicker`, `providerStatus` and `ProviderMark` stay** in
  `components/settings/`; they are shared by onboarding and other surfaces, not
  only settings.
- **`components/SettingsOverlay.tsx`** remains the app-facing default export
  shim that `AppShell` and `AgentWorkspace` import.

## Remaining shims

| Shim | Consumers left |
|---|---|
| `components/settings/SettingsOverlay.tsx` | `components/SettingsOverlay.tsx`, `AppShell`, `AgentWorkspace` |
| `components/settings/settingsNav.ts` | `agent-window/onboarding/useFirstRunProviderGate.ts`, `agent-window/canvas/ProjectScopeBar.tsx`, `packages/agent-ui/composer/ModelPicker.tsx` |
| `components/settings/shared.tsx` | outside-area components (e.g. `components/lsp/LspAutoInstallSetting.tsx`) |

In-area consumers import `packages/settings/*` directly; the shims stay only
while an out-of-area importer still uses them.

## Known gaps

- Ownership is declared per section, not per control. `SettingsOwnership`
  supports a `keys` list, and every section declares scope + owner, but a
  per-control audit (each switch/select naming its own key) is the next slice.
- The ADE and IDE still mount the same shell with an `embedded` flag; there is
  no separate surface composition to extract.
- Hidden sections (`extensions`) stay compiled and reachable by direct request,
  exactly as before.
- Every settings font size now derives from the `--font-*` scale (`calc()` keeps
  sub-base labels at their old default size while still scaling). Radius
  literals without an exact token (7/9/10/11/13/15px) remain in tab CSS; a new
  step belongs in `packages/ui/tokens`, not a local literal.
