// Languages contributed by enabled extensions.
//
// The registration itself is not here: `monacoSetup.registerExtensionLanguage`
// owns it, because that module already owns every other HARU language id and
// every other file-extension route — one registration path, not a second one.
// This file is the consumer: it reads the merged contributions, decides which
// ids are still wanted, and reports what happened.
//
// Enabled-only is what this seam enforces. The backend already drops a disabled
// extension's contributions before they are merged, so this reads only
// `mergedExtensions()` and never the listing — one source of truth, and the same
// one the palette reads. Additive is enforced one layer down, where the built-ins
// are visible; this layer reports its outcome.
//
// `syncExtensionLanguages` never rejects. It runs alongside the command and
// keybinding syncs on the same refresh, and a failed read has to leave the
// editor exactly as HARU built it rather than take the window down with it.

import { mergedExtensions, extensionErrorText, type MergedExtensions } from './api';
import type { ExtensionLanguageOutcome } from '../editor/monacoSetup';

/**
 * Compile-time flavor flag: the ADE-only bundle (`vite build --mode ade`) has
 * no editor, so there is no Monaco to register extension languages with. The
 * comparison is against a literal after Vite's define pass, which makes the
 * monacoSetup dynamic import below dead code - tree-shaken out of ADE builds
 * so the Monaco bundle never ships in the ADE installer.
 */
const ADE_ONLY = import.meta.env.MODE === 'ade';

/** An extension asked for an id that something already owned. */
export interface LanguageConflict {
  id: string;
  extension_id: string;
}

/** What one sync did, and what it could not do. */
export interface LanguageSyncResult {
  /** Languages this sync added to monaco. */
  registered: number;
  /** Ids an extension asked for that were already taken, and by whom. */
  conflicts: LanguageConflict[];
  /** Extension languages withdrawn because nothing contributes them any more. */
  withdrawn: string[];
  error: string | null;
}

/**
 * Register every contributed language and drop the ones no longer contributed.
 *
 * Called on mount and whenever the command palette opens — the same refresh the
 * contributed commands and keybindings use, so a user who just dropped an
 * extension folder in sees it without a restart.
 */
export async function syncExtensionLanguages(): Promise<LanguageSyncResult> {
  // No editor in this flavor: nothing to register, nothing to withdraw.
  if (ADE_ONLY) return { registered: 0, conflicts: [], withdrawn: [], error: null };

  const { registerExtensionLanguage, pruneExtensionLanguages } = await import('../editor/monacoSetup');

  let merged: MergedExtensions;
  try {
    merged = await mergedExtensions();
  } catch (e: unknown) {
    return { registered: 0, conflicts: [], withdrawn: [], error: extensionErrorText(e) };
  }

  const active = new Set<string>();
  const conflicts: LanguageConflict[] = [];
  let registered = 0;

  for (const contribution of merged.languages) {
    // An empty id cannot be registered and cannot be matched later, so it is not
    // counted as wanted either: recording it would keep a stale language alive.
    const id = typeof contribution.value.id === 'string' ? contribution.value.id.trim() : '';
    if (!id) continue;
    active.add(id);

    let outcome: ExtensionLanguageOutcome;
    try {
      outcome = registerExtensionLanguage(contribution.value);
    } catch (e: unknown) {
      // A grammar that monaco rejects must cost that one language. The built-ins
      // are already registered by then, so nothing below is at risk.
      console.error(
        `[extensions] language "${id}" from ${contribution.extension_id} could not be registered`,
        e,
      );
      conflicts.push({ id, extension_id: contribution.extension_id });
      continue;
    }
    if (outcome === 'registered') {
      registered += 1;
      continue;
    }
    conflicts.push({ id, extension_id: contribution.extension_id });
    // The one sink that already exists: the frontend log bridge forwards
    // console.error verbatim into ~/.haru/logs. A manifest shipping the design
    // doc's own example (`rust`, `zig`, `toml`) will hit this on every sync, and
    // an author who believes their language extension did nothing deserves a
    // line to find.
    console.error(
      `[extensions] language "${id}" from ${contribution.extension_id} is already a Aleph language; ` +
        "keeping Aleph's grammar.",
    );
  }

  // Runs even when nothing was registered: a disabled extension's languages have
  // to stop routing to files, which is what makes the toggle take effect without
  // a window reload.
  let withdrawn: string[] = [];
  try {
    withdrawn = pruneExtensionLanguages(active);
  } catch (e: unknown) {
    return { registered, conflicts, withdrawn, error: extensionErrorText(e) };
  }

  return { registered, conflicts, withdrawn, error: null };
}
