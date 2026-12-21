import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useStore } from '../../../store';
import { listSkills, type SkillInfo } from '../../../lib/api/skills';
import type { ComposerAction, ComposerActionRunContext } from './types';

// --- Builtin actions --------------------------------------------------------
// Bodies moved verbatim from CommandInputWidget's handleSelectSlashCommand.

export const BUILTIN_COMPOSER_ACTIONS: ComposerAction[] = [
  {
    id: 'commit',
    title: '/commit',
    description: 'Generate AI commit message for staged changes',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => {
      setInput('');
      useStore.getState().addNotification('Generating AI commit message...', 'info');
      import('../../../lib/agent/context').then(({ generateCommitMessage }) => {
        generateCommitMessage('', []).then((msg) => {
          if (msg) setInput(msg);
        });
      });
    },
  },
  {
    id: 'clear',
    title: '/clear',
    description: 'Clear active chat thread history',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => {
      setInput('');
      useStore.getState().clearChatHistory();
    },
  },
  {
    id: 'git',
    title: '/git',
    description: 'Toggle Git Workspace panel',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => {
      setInput('');
      window.dispatchEvent(new CustomEvent('haru:open-git'));
    },
  },
  {
    id: 'help',
    title: '/help',
    description: 'Show Aleph features & slash command guide',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => {
      setInput('');
      useStore.getState().addPilotChatMessage(
        'assistant',
        '**Aleph Slash Commands & Shortcuts:**\n' +
        '- `/commit` — Generate AI commit message\n' +
        '- `/clear` — Clear chat history\n' +
        '- `/git` — Toggle Git Workspace panel\n' +
        '- `/goal <text>` — Set the thread goal and start it\n' +
        '- `/btw <text>` — Add a side note without changing the goal\n' +
        '- `/context` — Show what occupies the model context\n' +
        '- `/pr <goal>` — Start the background PR reviewer\n' +
        '- `/bug <goal>` — Start the background bug hunter\n' +
        '- `/help` — Show this guide\n' +
        '- `@<filename>` — Attach file or folder context\n' +
        '- `Ctrl+T` — New Session Tab | `Ctrl+`` — Toggle Terminal | `Ctrl+K` — Focus Input'
      );
    },
  },
  {
    id: 'goal',
    title: '/goal',
    description: 'Set a thread goal and definition of done',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => setInput('/goal '),
  },
  {
    id: 'btw',
    title: '/btw',
    description: 'Add a side note without changing the goal',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => setInput('/btw '),
  },
  {
    id: 'context',
    title: '/context',
    description: 'Show what occupies the model context',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => setInput('/context'),
  },
  {
    id: 'pr',
    title: '/pr',
    description: 'Start the background PR reviewer',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => setInput('/pr '),
  },
  {
    id: 'bug',
    title: '/bug',
    description: 'Start the background bug hunter',
    source: 'builtin',
    run: ({ setInput }: ComposerActionRunContext) => setInput('/bug '),
  },
];

// --- Extensible registry (future MCP items) ---------------------------------

const actionRegistry = new Map<string, ComposerAction>();
const registryListeners = new Set<() => void>();

function notifyRegistryChanged() {
  registryListeners.forEach((l) => l());
}

/** Register an extra slash action (e.g. a typed MCP tool). Latest wins per id. */
export function registerComposerAction(action: ComposerAction): void {
  actionRegistry.set(action.id, action);
  notifyRegistryChanged();
}

export function unregisterComposerAction(id: string): void {
  if (actionRegistry.delete(id)) notifyRegistryChanged();
}

// --- Matching ---------------------------------------------------------------
// Identical haystack semantics to the original slashItemMatches.

export const slashItemMatches = (c: ComposerAction, query: string) => {
  const q = query.toLowerCase();
  const hay = c.source === 'skill'
    ? `/skill:${c.title.toLowerCase()} ${c.title.toLowerCase()} ${(c.description ?? '').toLowerCase()}`
    : `${c.title.toLowerCase()} ${(c.description ?? '').toLowerCase()}`;
  return hay.includes(q);
};

const toSkillActions = (all: SkillInfo[]): ComposerAction[] =>
  all
    .filter((s) => s.user_invocable !== false)
    .map((s) => ({
      id: `skill:${s.name}`,
      title: s.name,
      description: s.description.length > 80 ? `${s.description.slice(0, 80)}…` : s.description,
      source: 'skill' as const,
    }));

// --- Hook -------------------------------------------------------------------

export interface UseSlashActionsOptions {
  projectRoot?: string | null;
  inputRef: { current: string };
  textareaRef: { current: HTMLTextAreaElement | null };
  setInput: (val: string) => void;
  /** Called when a skill command is inserted so the host can add its pill. */
  onSkillPill?: (name: string) => void;
}

export function useSlashActions(options: UseSlashActionsOptions) {
  const optionsRef = useRef(options);
  optionsRef.current = options;

  // Slash trigger query - null means closed.
  const [query, setQuery] = useState<string | null>(null);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [skillActions, setSkillActions] = useState<ComposerAction[]>([]);
  // The registry is module-level mutable state, so the memo below cannot see it
  // change on its own. Mirroring the entries into state is what makes
  // `registeredActions` a real dependency of the memo - a version counter read
  // only in the dependency array would leave the memo looking at a list it never
  // observed, and would be a stale cache the moment anything else invalidated it.
  const [registeredActions, setRegisteredActions] = useState<ComposerAction[]>(
    () => Array.from(actionRegistry.values()),
  );

  useEffect(() => {
    const listener = () => setRegisteredActions(Array.from(actionRegistry.values()));
    registryListeners.add(listener);
    return () => { registryListeners.delete(listener); };
  }, []);

  const refreshSkills = useCallback(async () => {
    const dir = useStore.getState().currentDir || '.';
    try {
      const all = await listSkills(dir);
      setSkillActions(toSkillActions(all));
    } catch {
      setSkillActions([]);
    }
  }, []);

  useEffect(() => {
    refreshSkills();
  }, [refreshSkills]);

  // Order preserved from the original: builtins ? registered ? skills.
  const allActions = useMemo<ComposerAction[]>(
    () => [...BUILTIN_COMPOSER_ACTIONS, ...registeredActions, ...skillActions],
    [registeredActions, skillActions],
  );

  const filtered = useMemo(() => {
    if (query === null) return [];
    const matched = allActions.filter((c) => slashItemMatches(c, query));
    return matched.length > 0 ? matched : allActions;
  }, [query, allActions]);

  const hasExactMatch = useMemo(() => {
    if (query === null) return false;
    return allActions.some((c) => slashItemMatches(c, query));
  }, [query, allActions]);

  const open = useCallback((q: string) => {
    setQuery(q);
    setSelectedIndex(0);
  }, []);

  const close = useCallback(() => setQuery(null), []);

  const moveDown = useCallback(() => {
    setSelectedIndex((i) => (i + 1) % Math.max(1, filtered.length));
  }, [filtered.length]);

  const moveUp = useCallback(() => {
    setSelectedIndex((i) => (i - 1 + filtered.length) % Math.max(1, filtered.length));
  }, [filtered.length]);

  /**
   * Skills rewrite the trailing `/query` token into `/skill:<name>` text and
   * request a pill; everything else delegates to run(). Mirrors the original
   * handleSelectSlashCommand exactly (popup closes first).
   */
  const select = useCallback((item: ComposerAction) => {
    setQuery(null);
    if (item.source === 'skill') {
      const name = item.title;
      const { inputRef, textareaRef, setInput, onSkillPill } = optionsRef.current;
      const val = inputRef.current;
      const cursorPos = textareaRef.current?.selectionStart ?? val.length;
      const textBefore = val.slice(0, cursorPos);
      const textAfter = val.slice(cursorPos);
      const newBefore = textBefore.replace(/\/[\w-]*$/, `/skill:${name}`);
      const updated = newBefore + textAfter;
      setInput(updated);
      inputRef.current = updated;
      onSkillPill?.(name);
      return;
    }
    const { inputRef, setInput, projectRoot } = optionsRef.current;
    item.run?.({ projectRoot: projectRoot ?? null, input: inputRef.current, setInput });
  }, []);

  /** Confirm the currently highlighted row (Enter/Tab). */
  const confirm = useCallback(() => {
    if (filtered[selectedIndex]) select(filtered[selectedIndex]);
  }, [filtered, selectedIndex, select]);

  return {
    query,
    isOpen: query !== null,
    actions: allActions,
    builtins: BUILTIN_COMPOSER_ACTIONS,
    filtered,
    hasExactMatch,
    selectedIndex,
    open,
    close,
    moveDown,
    moveUp,
    select,
    confirm,
    refreshSkills,
  };
}

export type SlashActionsController = ReturnType<typeof useSlashActions>;
