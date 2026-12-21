// Extension-contributed commands, registered into the existing command registry.
//
// The registry (`lib/commands/registry.ts`) is the palette's only source of
// rows, so an extension command becomes reachable the moment it is registered
// here — no palette change, and nothing that knows extensions exist.
//
// A declarative extension has no code to run, so there is no implementation to
// attach. `run` therefore says so in the one place the user is already looking,
// rather than silently doing nothing: a command row that vanishes on invocation
// reads as a broken palette, not as a language feature that arrived ahead of its
// runtime. Layer 2 (`docs/EXTENSIONS.md`) replaces this with the WebView host.

import { registerCommand } from '../commands/registry';
import type { HaruCommand } from '../commands/registry';
import { mergedExtensions, extensionErrorText, type ExtensionCommand } from './api';

/**
 * The palette row for one contributed command.
 *
 * `subtitle` names the extension, because the command id already does and the
 * palette searches titles — an extension's `Rust: New Cargo Project` has to be
 * findable by "rust" and attributable to whoever shipped it.
 */
export function commandForContribution(
  contribution: ExtensionCommand,
  extensionId: string,
  notify: (message: string) => void,
): HaruCommand {
  return {
    id: contribution.id,
    title: contribution.title,
    subtitle: `Extension: ${extensionId}`,
    keywords: [extensionId, ...contribution.id.split('.')],
    mode: 'global',
    run: () => {
      notify(
        `'${contribution.title}' comes from the '${extensionId}' extension, which is declarative — ` +
          'it contributes the command but cannot run it yet. Code execution arrives with the ' +
          'extension host.',
      );
    },
  };
}

/** Why extension commands could not be loaded, for the caller to surface. */
export interface SyncResult {
  registered: number;
  error: string | null;
}

/**
 * Register every contributed command, and return how many there were.
 *
 * Never throws: this runs on palette open, and a failed read must leave the
 * palette working with HARU's own commands rather than take it down.
 *
 * Commands accumulate in the registry, which is a `Map` keyed by id, so
 * re-registering an unchanged set is idempotent and a disabled extension's row
 * disappears on the next sync — the registry has no unregister, which is the one
 * honest limitation: a command disabled mid-session stays in the palette until
 * HARU restarts. The reported count is what the extension's *current* state says,
 * so nothing claims otherwise.
 */
export async function syncExtensionCommands(
  notify: (message: string) => void,
): Promise<SyncResult> {
  try {
    const merged = await mergedExtensions();
    const commands = merged.commands.map((c) =>
      commandForContribution(c.value, c.extension_id, notify),
    );
    for (const command of commands) registerCommand(command);
    return { registered: commands.length, error: null };
  } catch (e: unknown) {
    return { registered: 0, error: extensionErrorText(e) };
  }
}