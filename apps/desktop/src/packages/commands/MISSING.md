# @haru/commands - missing / still duplicated

The registry, shortcut parsing and the keyboard provider are canonical here.
What is not done yet:

## Still in the app

- **`layouts/AppShell.tsx` owns the IDE keymap.** Its capture-phase dispatcher
  matches persisted shortcuts with an inline `match()` function and a long
  `if/else` chain. `KeyboardShortcutProvider` implements the same contract, but
  the shell is outside this extraction's ownership, so it still runs the old
  chain. Migrating it is the next slice; until then both matchers must agree.
- **`lib/commands/haruCommands.tsx` stays.** Command `run()` bodies import
  stores, Monaco and Tauri APIs; moving them into a package would invert the
  dependency direction. Only the registry data boundary moved.
- **`lib/editor/editorCommands.ts` and `lib/extensions/commands.ts` stay.**
  They register into the same registry, so the palette already sees one list.

## Known gaps

- `haruCommands` resolves shortcuts from `DEFAULT_SHORTCUTS` at seed time. The
  palette reads the live `shortcuts` map for commands that declare
  `shortcutKey`, so a rebinding shows immediately there; the registry's stored
  `shortcut` string stays the default.
- Extension commands have no category unless their manifest command declares
  one; they normalise to `extension`/`general` via the subtitle rule.
- `packages/workbench/providers/KeyboardShortcutProvider.tsx` is a generic
  declarative shortcut surface. This package's provider is registry-backed;
  the two share chord semantics but not code yet. Workbench is outside this
  extraction's ownership, so unifying them is a follow-up.
