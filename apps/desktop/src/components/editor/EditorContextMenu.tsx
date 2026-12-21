/**
 * EditorContextMenu - right-click menu for the Monaco surface.
 *
 * Self-contained on purpose: `contextmenu` is disabled in the editor options
 * (so monaco's own menu never competes) and the browser's native menu is
 * suppressed by preventDefault in the `onContextMenu` handler that opens this.
 * Keyboard-navigable (arrows / Home / End / Enter / Space / Escape), dismissed
 * by outside pointer-down, window blur, resize, or any editor content change.
 */
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import {
  ScissorsIcon as Scissor01Icon,
  ClipboardTextIcon as ClipboardCopyIcon,
  ClipboardTextIcon as ClipboardPasteIcon,
  CodeIcon as SearchCodeIcon,
  ListMagnifyingGlassIcon as SearchList01Icon,
  CheckSquareIcon as Task01Icon,
  PencilSimpleIcon as PencilEdit01Icon,
  CodeIcon as SourceCodeIcon,
  MagicWandIcon as MagicWand01Icon,
  ChatCircleIcon as Comment01Icon,
  ChatCircleIcon as Comment02Icon,
  CopyIcon as Copy01Icon,
  AlignTopIcon,
  AlignBottomIcon,
  TrashIcon as Delete02Icon,
  ChatCircleDotsIcon as AiChat01Icon,
  TerminalIcon,
  EyeIcon,
  GitDiffIcon as GitCompareIcon,
  BookOpenIcon as BookOpen01Icon,
  CodeIcon,
  TestTubeIcon as TestTube01Icon,
  TextTIcon as TextIcon,
} from '@phosphor-icons/react';
import type { editor as MonacoEditorNs } from 'monaco-editor';
import {
  EDITOR_ACTIONS,
  runEditorAction,
  hasEditorAction,
  formatDocument,
  addFileToChat,
  runFileInTerminal,
  notify,
} from './editorActions';
import './editor-overlays.css';

const EASE = [0.16, 1, 0.3, 1] as const;

export interface EditorContextMenuProps {
  /** Viewport coordinates of the right-click. */
  x: number;
  y: number;
  path: string;
  fileName: string;
  ext: string;
  uri: string;
  /** The live monaco editor instance, captured when the menu opened. */
  editor: MonacoEditorNs.ICodeEditor;
  readOnly: boolean;
  /** Open the diff for this file, or close it if one is showing. */
  onToggleDiff: () => void;
  /** Collect the symbol under the caret's references into the docked list. */
  onFindUsages: () => void;
  /** Open monaco's peek on every reference to the symbol under the caret. The
   *  locations have to be fetched first - the peek command takes them as
   *  arguments, so running it bare opens an empty widget that reads as a broken
   *  menu item. */
  onPeekReferences: () => void;
  /** Open the inline AI overlay for the current selection. */
  onAiAction?: (kind: 'explain' | 'refactor' | 'tests' | 'docs' | 'inline' | 'completion') => void;
  onClose: () => void;
}

interface ItemSpec {
  key: string;
  icon: IconSvgElement;
  label: string;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  run: () => void | Promise<void>;
}

type Line = ItemSpec | 'divider';

const CAPABILITY_ACTIONS = {
  definition: EDITOR_ACTIONS.goToDefinition,
  references: EDITOR_ACTIONS.goToReferences,
  rename: EDITOR_ACTIONS.rename,
  formatSelection: EDITOR_ACTIONS.formatSelection,
  quickFix: EDITOR_ACTIONS.quickFix,
} as const;

type CapabilityKey = keyof typeof CAPABILITY_ACTIONS;

export default function EditorContextMenu({
  x, y, path, fileName, ext, uri, editor, readOnly, onToggleDiff, onFindUsages, onPeekReferences, onAiAction, onClose,
}: EditorContextMenuProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const [clamped, setClamped] = useState<{ top: number; left: number } | null>(null);

  // Which optional actions this document can actually service. Probed once on
  // open so a greyed-out entry reflects a real capability gap.
  const [caps, setCaps] = useState<Record<CapabilityKey, boolean>>({
    definition: false,
    references: false,
    rename: false,
    formatSelection: false,
    quickFix: false,
  });

  useEffect(() => {
    let live = true;
    void (async () => {
      const keys = Object.keys(CAPABILITY_ACTIONS) as CapabilityKey[];
      const results = await Promise.all(
        keys.map((k) => hasEditorAction(editor, CAPABILITY_ACTIONS[k])),
      );
      if (!live) return;
      const next = {} as Record<CapabilityKey, boolean>;
      keys.forEach((k, i) => { next[k] = results[i]; });
      setCaps(next);
    })();
    return () => { live = false; };
  }, [editor]);

  const fire = useCallback(
    (fn: () => void | Promise<void>) => async () => {
      onClose();
      try {
        await fn();
      } catch (e) {
        await notify(`Editor action failed: ${String(e)}`, 'error');
      }
    },
    [onClose],
  );

  const lines: Line[] = [
    {
      key: 'cut', icon: Scissor01Icon, label: 'Cut', shortcut: 'Ctrl X', disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.cut); }),
    },
    {
      key: 'copy', icon: ClipboardCopyIcon, label: 'Copy', shortcut: 'Ctrl C',
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.copy); }),
    },
    {
      key: 'paste', icon: ClipboardPasteIcon, label: 'Paste', shortcut: 'Ctrl V', disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.paste); }),
    },
    'divider',
    {
      key: 'definition', icon: SearchCodeIcon, label: 'Go to Definition', shortcut: 'F12',
      disabled: !caps.definition,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.goToDefinition); }),
    },
    {
      key: 'references', icon: Task01Icon, label: 'Go to References', shortcut: 'Shift F12',
      disabled: !caps.references,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.goToReferences); }),
    },
    {
      // The cross-file answer, as a list the user can read. Distinct from "Go to
      // References", which hands the query to monaco and navigates away from the
      // buffer - that is the right move when you know which reference you want
      // and the wrong one when you do not.
      key: 'find-usages', icon: SearchList01Icon, label: 'Find all References', shortcut: 'Ctrl Shift K',
      run: fire(() => { onFindUsages(); }),
    },
    {
      // The cross-file answer, as a peek instead of a navigation. Reaches the
      // same command the Ctrl+Shift+F12 binding does, with the locations the
      // surface already fetched for the list - one path, not two.
      key: 'peek-references', icon: EyeIcon, label: 'Peek References', shortcut: 'Ctrl Shift F12',
      run: fire(() => { onPeekReferences(); }),
    },
    {
      key: 'rename', icon: PencilEdit01Icon, label: 'Rename Symbol', shortcut: 'F2',
      disabled: readOnly || !caps.rename,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.rename); }),
    },
    'divider',
    {
      // The diff is a MODE of the surface, so opening it unmounts the file
      // editor - which is the editor this menu was opened from. One-way by
      // construction: there is no reachable state in which the diff is showing
      // and this menu is open, and the surface's own toolbar button (and Escape)
      // are what close it. The handler is still the toggle, so a future
      // keyboard path into this menu does the right thing in both directions.
      key: 'toggle-diff', icon: GitCompareIcon,
      label: 'Compare with Last Commit', shortcut: 'Ctrl Shift D',
      run: fire(() => { onToggleDiff(); }),
    },
    'divider',
    {
      key: 'format-document', icon: SourceCodeIcon, label: 'Format Document',
      shortcut: 'Shift Alt F', disabled: readOnly,
      run: fire(async () => {
        const result = await formatDocument({ editor, path, ext, uri });
        if (result === 'formatted') await notify(`Formatted ${fileName}`, 'success');
        else if (result === 'unchanged') await notify(`${fileName} is already formatted`, 'info');
        else await notify('No formatter available for this language.', 'error');
      }),
    },
    {
      key: 'format-selection', icon: MagicWand01Icon, label: 'Format Selection',
      shortcut: 'Ctrl K Ctrl F', disabled: readOnly || !caps.formatSelection,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.formatSelection); }),
    },
    {
      key: 'quick-fix', icon: MagicWand01Icon, label: 'Quick Fix…', shortcut: 'Ctrl .',
      disabled: !caps.quickFix,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.quickFix); }),
    },
    'divider',
    {
      key: 'ai-explain', icon: BookOpen01Icon, label: 'Explain Selection',
      disabled: !onAiAction,
      run: fire(() => { onAiAction?.('explain'); }),
    },
    {
      key: 'ai-refactor', icon: CodeIcon, label: 'Refactor Selection with AI…',
      disabled: !onAiAction || readOnly,
      run: fire(() => { onAiAction?.('refactor'); }),
    },
    {
      key: 'ai-tests', icon: TestTube01Icon, label: 'Generate Tests with AI…',
      disabled: !onAiAction,
      run: fire(() => { onAiAction?.('tests'); }),
    },
    {
      key: 'ai-docs', icon: TextIcon, label: 'Generate Documentation with AI…',
      disabled: !onAiAction,
      run: fire(() => { onAiAction?.('docs'); }),
    },
    {
      key: 'ai-edit', icon: MagicWand01Icon, label: 'Edit with AI…', shortcut: 'Ctrl Alt I',
      disabled: !onAiAction || readOnly,
      run: fire(() => { onAiAction?.('inline'); }),
    },
    'divider',
    {
      key: 'toggle-line-comment', icon: Comment01Icon, label: 'Toggle Line Comment',
      shortcut: 'Ctrl /', disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.toggleLineComment); }),
    },
    {
      key: 'toggle-block-comment', icon: Comment02Icon, label: 'Toggle Block Comment',
      shortcut: 'Shift Alt A', disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.toggleBlockComment); }),
    },
    'divider',
    {
      key: 'duplicate-line', icon: Copy01Icon, label: 'Duplicate Line',
      shortcut: 'Shift Alt Down', disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.duplicateLine); }),
    },
    {
      key: 'move-line-up', icon: AlignTopIcon, label: 'Move Line Up', shortcut: 'Alt Up',
      disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.moveLineUp); }),
    },
    {
      key: 'move-line-down', icon: AlignBottomIcon, label: 'Move Line Down', shortcut: 'Alt Down',
      disabled: readOnly,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.moveLineDown); }),
    },
    {
      key: 'delete-line', icon: Delete02Icon, label: 'Delete Line', shortcut: 'Ctrl Shift K',
      disabled: readOnly, danger: true,
      run: fire(async () => { await runEditorAction(editor, EDITOR_ACTIONS.deleteLine); }),
    },
    'divider',
    {
      key: 'add-file-to-chat', icon: AiChat01Icon, label: 'Add File to Chat',
      run: fire(() => addFileToChat(path)),
    },
    {
      key: 'run-in-terminal', icon: TerminalIcon, label: 'Run in Terminal',
      run: fire(() => runFileInTerminal(path)),
    },
  ];

  const items = lines.filter((l): l is ItemSpec => l !== 'divider');
  const enabled = items.filter((i) => !i.disabled);
  const firstEnabled = enabled[0]?.key ?? null;

  // Flip the menu back inside the viewport once its measured size is known.
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    const { width, height } = node.getBoundingClientRect();
    setClamped({
      left: Math.max(8, Math.min(x, window.innerWidth - width - 8)),
      top: Math.max(8, Math.min(y, window.innerHeight - height - 8)),
    });
  }, [x, y, lines.length]);

  useEffect(() => {
    if (activeKey === null && firstEnabled) setActiveKey(firstEnabled);
  }, [activeKey, firstEnabled]);

  useEffect(() => {
    if (!activeKey) return;
    const target = ref.current?.querySelector<HTMLElement>(`[data-menu-key="${activeKey}"]`);
    target?.focus();
  }, [activeKey, caps]);

  const move = (delta: number) => {
    if (enabled.length === 0) return;
    const from = enabled.findIndex((i) => i.key === activeKey);
    const next = (Math.max(0, from) + delta + enabled.length) % enabled.length;
    setActiveKey(enabled[next].key);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    switch (e.key) {
      case 'Escape':
        e.preventDefault();
        onClose();
        return;
      case 'ArrowDown':
        e.preventDefault();
        move(1);
        return;
      case 'ArrowUp':
        e.preventDefault();
        move(-1);
        return;
      case 'Home':
        e.preventDefault();
        if (enabled[0]) setActiveKey(enabled[0].key);
        return;
      case 'End':
        e.preventDefault();
        if (enabled.length) setActiveKey(enabled[enabled.length - 1].key);
        return;
      case 'Enter':
      case ' ': {
        e.preventDefault();
        const item = items.find((i) => i.key === activeKey);
        if (item && !item.disabled) void item.run();
        return;
      }
      default:
    }
  };

  // Dismiss on anything that invalidates the anchor. Escape is handled here (not
  // in a capture listener) so the menu's own arrow-key handling survives.
  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const onEscape = (e: KeyboardEvent) => { if (e.key === 'Escape') onClose(); };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onEscape);
    window.addEventListener('blur', onClose);
    window.addEventListener('resize', onClose);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onEscape);
      window.removeEventListener('blur', onClose);
      window.removeEventListener('resize', onClose);
    };
  }, [onClose]);

  const header = path.length > 44 ? `…${path.slice(-42)}` : path;

  return (
    <motion.div
      ref={ref}
      className="haru-editor-menu"
      role="menu"
      aria-label="Editor actions"
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.14, ease: EASE }}
      style={{ top: clamped?.top ?? y, left: clamped?.left ?? x }}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
    >
      <div className="haru-editor-menu__header" title={path}>{header}</div>

      {lines.map((line, i) => {
        if (line === 'divider') return <div key={`divider-${i}`} className="haru-editor-menu__divider" />;
        return (
          <button
            key={line.key}
            type="button"
            role="menuitem"
            data-menu-key={line.key}
            className="haru-editor-menu__item"
            data-danger={line.danger ? 'true' : undefined}
            aria-disabled={line.disabled ? 'true' : undefined}
            tabIndex={line.key === activeKey ? 0 : -1}
            onClick={() => { if (!line.disabled) void line.run(); }}
          >
            <span className="haru-editor-menu__item-icon">
              <PhosphorIcon icon={line.icon} size={15} strokeWidth={1.6} color="currentColor" />
            </span>
            <span className="haru-editor-menu__item-label">{line.label}</span>
            {line.shortcut && <span className="haru-kbd">{line.shortcut}</span>}
          </button>
        );
      })}
    </motion.div>
  );
}
