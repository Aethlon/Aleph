// The dock command palette - a searchable list of terminal actions.
//
// Pure on purpose: the palette's whole difficulty is WHICH commands are offered
// and in what order, and both have to be assertable without a DOM, a PTY or a
// running dock. The component (`TerminalCommandPalette.tsx`) does the keyboard
// and the chrome; everything below is a function of a state snapshot.
//
// Matching is a subsequence match, not a substring one, because the actions are
// phrased as sentences ("Split the pane to the right") while people type
// fragments ("split right", "sr", "even"). Substring matching would need the
// label to be written the way it is typed, and would break on "clr" vs "clear".
//
// Ordering is score, then the caller's declared order, so a stable list never
// reshuffles between keystrokes - a palette that reorders as you type is
// unusable, because the row you were about to press moves.

/** Icon key, mapped to a Hugeicons glyph by the component. */
export type PaletteIcon =
  | 'split-right'
  | 'split-down'
  | 'even-out'
  | 'even-out-all'
  | 'new'
  | 'close-pane'
  | 'close-all'
  | 'kill'
  | 'clear'
  | 'focus'
  | 'next-tab'
  | 'prev-tab'
  | 'search'
  | 'settings'
  | 'run';

export type PaletteGroup = 'pane' | 'terminal' | 'task' | 'run';

export interface PaletteContext {
  /** Visible terminal panes, primary included. */
  paneCount: number;
  /** The pane keyboard actions and "focus" act on. */
  focusPane: string;
  /** Running tasks the palette can stop. */
  runningTasks: Array<{ key: string; label: string; killable: boolean }>;
  /** Per-project env profiles the palette can run. */
  profiles: Array<{ id: string; name: string; command: string }>;
}

export interface PaletteAction {
  id: string;
  /** The sentence shown in the row. */
  label: string;
  group: PaletteGroup;
  icon: PaletteIcon;
  /** Extra words the search matches, beyond `label`. */
  keywords?: string[];
  /** Keyboard hint chip, e.g. 'Ctrl+Shift+T'. */
  hint?: string;
  /** Muted right-hand note - the pane count, a cwd, a command line. */
  detail?: string;
  /**
   * Present-but-unrunnable actions still SHOW (greyed) rather than vanishing:
   * "Close this pane" on a single-pane dock is the user being told why the
   * button does nothing.
   */
  enabled?: boolean;
  /** Why it is disabled, as a tooltip. */
  disabledReason?: string;
  /** The payload the component hands back when the row is chosen. */
  run?: unknown;
}

/** Group labels, in the order the palette groups them. */
export const PALETTE_GROUP_LABELS: Record<PaletteGroup, string> = {
  pane: 'Panes',
  terminal: 'Terminal',
  task: 'Tasks',
  run: 'Run a task',
};

const GROUP_ORDER: PaletteGroup[] = ['pane', 'terminal', 'task', 'run'];

export function groupRank(group: PaletteGroup): number {
  const at = GROUP_ORDER.indexOf(group);
  return at === -1 ? GROUP_ORDER.length : at;
}

// -- building the list -------------------------------------------------------

/**
 * Every terminal action the dock offers right now.
 *
 * The pane cap is read from the context rather than imported, because
 * `splitLayout` owns the model and this file owns the commands; the caller
 * passes the count it already knows.
 */
export function buildPaletteActions(ctx: PaletteContext): PaletteAction[] {
  const manyPanes = ctx.paneCount > 1;
  const atCap = ctx.paneCount >= 4;
  const actions: PaletteAction[] = [
    {
      id: 'pane.split-right',
      label: 'Split the pane to the right',
      group: 'pane',
      icon: 'split-right',
      keywords: ['split', 'right', 'new pane', 'column', 'side'],
      hint: 'split right',
      detail: ctx.paneCount > 1 ? `${ctx.paneCount} of 4 panes` : '1 of 4 panes',
      enabled: !atCap,
      disabledReason: atCap ? 'The four-pane limit is reached' : undefined,
      run: { kind: 'split', direction: 'row' },
    },
    {
      id: 'pane.split-down',
      label: 'Split the pane below',
      group: 'pane',
      icon: 'split-down',
      keywords: ['split', 'down', 'new pane', 'row', 'stack', 'below'],
      hint: 'split down',
      detail: ctx.paneCount > 1 ? `${ctx.paneCount} of 4 panes` : '1 of 4 panes',
      enabled: !atCap,
      disabledReason: atCap ? 'The four-pane limit is reached' : undefined,
      run: { kind: 'split', direction: 'col' },
    },
    {
      id: 'pane.even-out',
      label: 'Even out the panes in this group',
      group: 'pane',
      icon: 'even-out',
      keywords: ['even', 'equal', 'rebalance', 'resize', 'reset', 'sizes'],
      detail: manyPanes ? `group of the focused pane (${ctx.focusPane})` : 'nothing is split',
      enabled: manyPanes,
      disabledReason: manyPanes ? undefined : 'Nothing is split yet',
      run: { kind: 'even-out-group' },
    },
    {
      id: 'pane.even-out-all',
      label: 'Even out every pane in the dock',
      group: 'pane',
      icon: 'even-out-all',
      keywords: ['even', 'all', 'equal', 'rebalance', 'every group', 'reset'],
      detail: manyPanes ? 'all groups' : 'nothing is split',
      enabled: manyPanes,
      disabledReason: manyPanes ? undefined : 'Nothing is split yet',
      run: { kind: 'even-out-all' },
    },
    {
      id: 'pane.close',
      label: 'Close this pane',
      group: 'pane',
      icon: 'close-pane',
      keywords: ['close', 'kill pane', 'remove', 'dispose'],
      detail: ctx.focusPane,
      enabled: manyPanes,
      disabledReason: manyPanes ? undefined : 'The primary pane cannot be closed',
      run: { kind: 'close-pane' },
    },
    {
      id: 'pane.close-all',
      label: 'Close every split',
      group: 'pane',
      icon: 'close-all',
      keywords: ['close', 'all', 'splits', 'reset', 'single pane'],
      enabled: manyPanes,
      disabledReason: manyPanes ? undefined : 'Nothing is split yet',
      run: { kind: 'close-all' },
    },
    {
      id: 'pane.focus',
      label: 'Focus the next pane',
      group: 'pane',
      icon: 'focus',
      keywords: ['focus', 'next', 'cycle', 'pane', 'switch'],
      detail: manyPanes ? 'cycles the focus ring' : 'nothing is split',
      enabled: manyPanes,
      disabledReason: manyPanes ? undefined : 'Nothing is split yet',
      run: { kind: 'focus-next-pane' },
    },
    {
      id: 'terminal.new',
      label: 'New terminal',
      group: 'terminal',
      icon: 'new',
      keywords: ['new', 'tab', 'shell', 'open', 'terminal'],
      hint: 'Ctrl+Shift+T',
      run: { kind: 'new-tab' },
    },
    {
      id: 'terminal.clear',
      label: 'Clear the terminal',
      group: 'terminal',
      icon: 'clear',
      keywords: ['clear', 'wipe', 'reset', 'scrollback', 'clean', 'cls'],
      hint: 'Ctrl+L',
      run: { kind: 'clear' },
    },
    {
      id: 'terminal.next-tab',
      label: 'Next terminal tab',
      group: 'terminal',
      icon: 'next-tab',
      keywords: ['next', 'tab', 'cycle', 'forward'],
      run: { kind: 'next-tab' },
    },
    {
      id: 'terminal.prev-tab',
      label: 'Previous terminal tab',
      group: 'terminal',
      icon: 'prev-tab',
      keywords: ['previous', 'tab', 'cycle', 'back'],
      run: { kind: 'prev-tab' },
    },
    {
      id: 'terminal.search',
      label: 'Find in the terminal',
      group: 'terminal',
      icon: 'search',
      keywords: ['find', 'search', 'grep', 'scrollback'],
      hint: 'Ctrl+F',
      run: { kind: 'search' },
    },
  ];

  for (const task of ctx.runningTasks) {
    actions.push({
      id: `task.kill:${task.key}`,
      label: `Stop ${task.label}`,
      group: 'task',
      icon: 'kill',
      keywords: ['stop', 'kill', 'end', 'terminate', task.label],
      detail: task.key,
      enabled: task.killable,
      disabledReason: task.killable ? undefined : 'This task has no handle the backend can stop',
      run: { kind: 'kill-task', taskKey: task.key },
    });
  }

  for (const profile of ctx.profiles) {
    actions.push({
      id: `run.profile:${profile.id}`,
      label: `Run ${profile.name}`,
      group: 'run',
      icon: 'run',
      keywords: ['run', 'task', profile.name, profile.command],
      detail: profile.command,
      run: { kind: 'run-profile', profileId: profile.id },
    });
  }

  return actions;
}

// -- filtering ---------------------------------------------------------------

/**
 * Score one action against a query, or null when it does not match.
 *
 * Subsequence over `label` + `keywords`, with three bonuses so the obvious
 * answer lands first: a hit at a word boundary, a hit at the very start, and a
 * contiguous run. The bonuses are ordered so a word-start hit always beats a
 * scattered one, whichever scored higher on length.
 */
export function scoreAction(action: PaletteAction, query: string): number | null {
  const q = query.trim().toLowerCase();
  if (!q) return 0;

  const label = action.label.toLowerCase();
  let best: number | null = null;

  const consider = (haystack: string, bonus: number) => {
    const score = subsequenceScore(haystack, q);
    if (score === null) return;
    const total = score + bonus;
    if (best === null || total > best) best = total;
  };

  consider(label, 40);
  for (const keyword of action.keywords ?? []) {
    const k = keyword.toLowerCase();
    // A keyword that IS the query is the strongest signal there is: the user
    // typed the word the command is filed under.
    consider(k, k === q ? 120 : k.startsWith(q) ? 60 : 20);
  }
  return best;
}

function subsequenceScore(haystack: string, needle: string): number | null {
  if (!haystack) return null;
  // The scores are CONSTANTS, not label-length dependent. A length penalty
  // would rank "Even out every pane in the dock" above "Even out the panes in
  // this group" purely because it is three characters shorter, which is not a
  // signal the user typed. Ties fall through to the declared order instead,
  // and the order is a deliberate choice (see `buildPaletteActions`).
  if (haystack === needle) return 200;
  if (haystack.startsWith(needle)) return 150;
  if (haystack.includes(needle)) return 110;
  if (!isSubsequence(needle, haystack)) return null;

  // Scattered match: reward contiguity and word starts so "split" picks
  // "Split the pane to the right" over "Close every split".
  let score = 10;
  let i = 0;
  for (let h = 0; h < haystack.length && i < needle.length; h++) {
    if (haystack[h] !== needle[i]) continue;
    const wordStart = h === 0 || haystack[h - 1] === ' ';
    if (wordStart) score += 12;
    if (h > 0 && haystack[h - 1] === needle[i - 1]) score += 6;
    i += 1;
  }
  return score;
}

function isSubsequence(needle: string, haystack: string): boolean {
  let i = 0;
  for (let h = 0; h < haystack.length && i < needle.length; h++) {
    if (haystack[h] === needle[i]) i += 1;
  }
  return i === needle.length;
}

/**
 * Filter and rank. An empty query returns everything, in the caller's order.
 * Ties break on the caller's index, never on the score alone, so the list is
 * stable while the user keeps typing.
 */
export function filterPalette(actions: PaletteAction[], query: string): PaletteAction[] {
  if (!query.trim()) return actions.slice();
  const scored: Array<{ action: PaletteAction; score: number; index: number }> = [];
  actions.forEach((action, index) => {
    const score = scoreAction(action, query);
    if (score !== null) scored.push({ action, score, index });
  });
  scored.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.index - b.index));
  return scored.map((entry) => entry.action);
}

/** Never more rows than this, however long the list is. */
export const MAX_PALETTE_ROWS = 40;

export function clampPaletteResults(actions: PaletteAction[]): PaletteAction[] {
  return actions.slice(0, MAX_PALETTE_ROWS);
}

// -- keyboard navigation -----------------------------------------------------

/** Wrap in both directions: palette lists are short and looping is expected. */
export function moveSelection(current: number, delta: number, count: number): number {
  if (count <= 0) return 0;
  if (current < 0) return delta > 0 ? 0 : count - 1;
  return ((current + delta) % count + count) % count;
}

/**
 * The row the palette should ACTUALLY run when Enter is pressed.
 *
 * Selection is not enough: a list whose only enabled row is the fourth one must
 * run that one, not the disabled first row. Falls back to the first enabled
 * row, and returns null when everything is disabled - Enter then does nothing,
 * which is honest.
 */
export function actionableIndex(actions: PaletteAction[], selected: number): number | null {
  if (actions.length === 0) return null;
  if (selected >= 0 && selected < actions.length && actions[selected].enabled !== false) return selected;
  return actions.findIndex((action) => action.enabled !== false);
}
