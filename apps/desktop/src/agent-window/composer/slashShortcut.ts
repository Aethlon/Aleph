/**
 * `/` focus shortcut for the agent composer.
 *
 * The shortcut is deliberately conservative: it only acts when the keystroke
 * would otherwise go nowhere (no editable field, no open menu/dialog, no
 * modifier). While the user is already typing, `/` belongs to the textarea and
 * keeps its literal meaning (which is also what opens the slash menu through
 * the normal input trigger).
 */

export interface SlashKeyEventLike {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  defaultPrevented: boolean;
  target: EventTarget | null;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  if (element.isContentEditable) return true;
  // `isContentEditable` is the live check in a browser; the attribute query
  // keeps the helper correct in jsdom and for children of an editor host.
  if (element.closest?.('[contenteditable="true"]')) return true;
  const tag = element.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

/** Dialogs, comboboxes and menus own `/` while they are open. */
export function hasBlockingSurface(doc: Document): boolean {
  return Boolean(
    doc.querySelector(
      '[aria-modal="true"], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]',
    ),
  );
}

export function shouldFocusComposerForSlash(event: SlashKeyEventLike, doc: Document): boolean {
  if (event.defaultPrevented) return false;
  if (event.key !== '/') return false;
  if (event.ctrlKey || event.metaKey || event.altKey) return false;
  if (isEditableTarget(event.target)) return false;
  if (hasBlockingSurface(doc)) return false;
  return true;
}

export interface SlashShortcutIntent {
  /** Text to leave in the composer. */
  value: string;
  /** Query for the slash menu, or null to leave it closed. */
  query: string | null;
  /** Caret position after focusing (1-based on the new value). */
  caret: number;
}

/**
 * Decide what `/` means for the current draft.
 *
 * - Empty draft: start a new slash command (`/`) and open the command list.
 * - Draft that is exactly an in-progress slash token: focus it and reopen the
 *   matching list so a parked command can be continued.
 * - Anything else: never rewrite the draft, just focus it at the end.
 */
export function slashShortcutIntent(current: string): SlashShortcutIntent {
  if (current.trim().length === 0) {
    return { value: '/', query: '', caret: 1 };
  }
  const inProgress = /^\/([\w:-]*)$/.exec(current);
  if (inProgress) {
    return { value: current, query: inProgress[1], caret: current.length };
  }
  return { value: current, query: null, caret: current.length };
}
