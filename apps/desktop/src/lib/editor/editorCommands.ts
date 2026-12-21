// Palette commands for the editor's source actions.
//
// These are registered from here rather than added to
// `lib/commands/haruCommands.tsx` because this module is loaded by
// `monacoSetup.ts` — the editor bootstrap - and the palette's own seed list is a
// different file with a different owner. Registering is additive and keyed by
// id, so the two lists coexist.
//
// Reach: the command palette (`Ctrl+K` ? "organize imports"). Organize imports
// was *already* reachable through monaco's built-in `editor.action.organizeImports`
// (`Shift+Alt+O`, and the Source Action… menu) - that is not what this adds.
// What this adds is a HARU-namespaced path that says *why* nothing happened
// (no server, not offered, the edit failed) instead of monaco's generic "No
// organize imports action available", and it is the only one that names the
// language server that declined.
//
// Extract/Inline deliberately have no menu entry: the lightbulb and the Source
// Action menu request a zero-width range at the caret, which is exactly the
// shape a refactoring refuses to work with. They need the real selection, so
// they go through a command.
import { createElement, type ComponentType } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  TreeStructureIcon as HierarchySquare02Icon,
  TreeStructureIcon as HierarchySquare03Icon,
  TreeStructureIcon as HierarchySquare05Icon,
  SortAscendingIcon as SortByUp01Icon,
  TextAaIcon as SelectLineIcon,
  ArrowsOutIcon as ExpandSelectionIcon,
} from '@phosphor-icons/react';
import { registerCommands, type CommandIconProps, type HaruCommand } from '../commands/registry';
import { useStore } from '../../store';
import { useLspStore } from '../lsp/lspStore';
import { getLspClient } from '../lsp/lspClient';
import { extForName, pathToUri } from './monacoSetup';
import {
  expandSelectionRanges,
  wholeLineRange,
  type SelectionRangeLike,
} from './lineSelection';
import {
  describeSourceAction,
  runCursorSourceAction,
  runRangeSourceAction,
  EXTRACT_FUNCTION_MATCHER,
  INLINE_FUNCTION_MATCHER,
  ORGANIZE_IMPORTS_MATCHER,
  type ActionMatcher,
  type SourceActionOutcome,
  type SourceActionRequest,
} from './sourceActions';

type HugeIconDef = Parameters<typeof PhosphorIcon>[0]['icon'];

/** Same shape as `haruCommands.tsx`'s `makeIcon`, without JSX in a .ts file. */
function makeIcon(icon: HugeIconDef): ComponentType<CommandIconProps> {
  return function CommandIcon({ size = 14, color = 'currentColor', strokeWidth = 1.5 }) {
    return createElement(PhosphorIcon, { icon, size, color, strokeWidth });
  };
}

function notify(message: string, level: 'info' | 'error' | 'success'): void {
  useStore.getState().addNotification(message, level);
}

/** Human name for a language, so "not offered" says whose server declined. */
const SERVER_LABELS: Record<string, string> = {
  ts: 'TypeScript',
  tsx: 'TypeScript',
  js: 'JavaScript',
  jsx: 'JavaScript',
  rs: 'rust-analyzer',
  py: 'pyright',
  go: 'gopls',
  rb: 'ruby-lsp',
  java: 'jdtls',
  cs: 'omnisharp',
  php: 'intelephense',
  lua: 'lua-language-server',
  c: 'clangd',
  cpp: 'clangd',
};

interface EditorContext {
  request: SourceActionRequest;
  /** True when the editor has a non-empty selection. */
  hasSelection: boolean;
}

type MonacoEditorInstance = import('monaco-editor').editor.ICodeEditor;

/**
 * The editor a source action should run against, and the range it should run
 * over: the selection when there is one, else the caret.
 *
 * `getEditors()[0]` rather than `getFocusCodeEditor()`: the standalone build's
 * focus tracking does not follow the dock, and a command that silently no-ops
 * because the caret is in a collapsed preview is worse than running against the
 * editor the user is looking at.
 */
async function editorContext(): Promise<EditorContext | null> {
  const monaco = await import('monaco-editor');
  const editor: MonacoEditorInstance | undefined = monaco.editor.getEditors()[0];
  const model = editor?.getModel();
  if (!editor || !model || model.isDisposed() || model.uri.scheme !== 'file') return null;
  const uri = pathToUri(model.uri.path || model.uri.toString());
  const ext = extForName(model.uri.path);
  const selection = editor.getSelection();
  const start = selection?.getStartPosition() ?? editor.getPosition();
  const end = selection?.getEndPosition() ?? editor.getPosition();
  if (!start || !end) return null;
  return {
    request: {
      ext,
      uri,
      startLine: start.lineNumber - 1,
      startCharacter: start.column - 1,
      endLine: end.lineNumber - 1,
      endCharacter: end.column - 1,
      diagnostics: useLspStore.getState().getDiagnostics(uri),
      serverLabel: SERVER_LABELS[ext] ?? `the ${ext} language server`,
    },
    hasSelection: start.lineNumber !== end.lineNumber || start.column !== end.column,
  };
}

/**
 * Open the hierarchy view on the symbol under the caret.
 *
 * A palette command rather than a context-menu entry, for the reason the rest of
 * this file gives: the menu here is monaco's, and the panel is HARU's - so the
 * palette is where a HARU-namespaced path to it belongs. It also names WHY nothing
 * opened, which is the whole point of this file's commands.
 *
 * The panel reads the active file itself (it follows the text tab the way the
 * outline does), so this only has to open it - and say so when there is no
 * language server for the file, because a hierarchy with no server behind it
 * would render the "not supported" card and leave the user none the wiser.
 */
async function openHierarchy(): Promise<void> {
  const context = await editorContext();
  if (!context) {
    notify('No file is open in an editor.', 'error');
    return;
  }
  const client = getLspClient();
  if (!context.request.ext) {
    notify('No language server is configured for this file.', 'error');
    return;
  }
  if (!client.isRunning(context.request.ext)) {
    notify(`No language server is running for .${context.request.ext} files.`, 'error');
    return;
  }
  // The literal id, not the constant from `builtinViews`: this module is loaded
  // by `monacoSetup.ts`, and importing the registry would drag the whole panel
  // tree (agents console, memory view, hierarchy) into the editor bootstrap.
  // `viewTabId` normalises, so a wrong prefix would still resolve.
  useStore.getState().openViewTab('hierarchy', 'Hierarchy');
}

/**
 * Whole-line selection from the palette (Select Line / Expand Selection).
 *
 * Same editor resolution as `editorContext` above (`getEditors()[0]`, file
 * models only) for the same reason: the palette is where a HARU-namespaced
 * path belongs, and saying "no file is open" beats silently doing nothing.
 * The range maths lives in `lineSelection.ts` — the same helpers the Monaco
 * surface's Ctrl+L / Alt+L / gutter / triple-click paths use — so the palette
 * and the keyboard can never disagree about what "the whole line" is
 * (column 1 through the newline; the decoration sync then paints the row).
 */
async function selectionEditor(): Promise<MonacoEditorInstance | null> {
  const monaco = await import('monaco-editor');
  const editor: MonacoEditorInstance | undefined = monaco.editor.getEditors()[0];
  const model = editor?.getModel();
  if (!editor || !model || model.isDisposed() || model.uri.scheme !== 'file') return null;
  return editor;
}

function applySelectionRanges(editor: MonacoEditorInstance, ranges: SelectionRangeLike[]): void {
  if (ranges.length === 0) return;
  if (ranges.length > 1 && typeof editor.setSelections === 'function') {
    editor.setSelections(
      ranges.map((r) => ({
        startLineNumber: r.startLineNumber,
        startColumn: r.startColumn,
        endLineNumber: r.endLineNumber,
        endColumn: r.endColumn,
        selectionStartLineNumber: r.startLineNumber,
        selectionStartColumn: r.startColumn,
        positionLineNumber: r.endLineNumber,
        positionColumn: r.endColumn,
      })),
    );
    return;
  }
  editor.setSelection(ranges[0]);
}

async function runSelectLine(): Promise<void> {
  const editor = await selectionEditor();
  const model = editor?.getModel();
  if (!editor || !model) {
    notify('No file is open in an editor.', 'error');
    return;
  }
  applySelectionRanges(editor, [wholeLineRange(model, editor.getPosition()?.lineNumber ?? 1)]);
  editor.focus();
}

async function runExpandSelection(): Promise<void> {
  const editor = await selectionEditor();
  const model = editor?.getModel();
  if (!editor || !model) {
    notify('No file is open in an editor.', 'error');
    return;
  }
  applySelectionRanges(
    editor,
    expandSelectionRanges(model, editor.getSelections?.() ?? [], editor.getPosition()),
  );
  editor.focus();
}

type RunMode = 'cursor' | 'range' | 'selection-required';

async function runSourceAction(label: string, matcher: ActionMatcher, mode: RunMode): Promise<void> {
  try {
    const context = await editorContext();
    if (!context) {
      notify('No file is open in an editor.', 'error');
      return;
    }
    if (!context.request.ext) {
      notify(`No language server is configured for this file - cannot ${label.toLowerCase()}.`, 'error');
      return;
    }
    if (mode === 'selection-required' && !context.hasSelection) {
      const { message, level } = describeSourceAction({ status: 'no-selection' }, label);
      notify(message, level);
      return;
    }
    const client = getLspClient();
    const outcome: SourceActionOutcome =
      mode === 'cursor'
        ? await runCursorSourceAction(client, context.request, matcher)
        : await runRangeSourceAction(client, context.request, matcher);
    const { message, level } = describeSourceAction(outcome, label);
    notify(message, level);
  } catch (e) {
    // A provider that throws must not take the palette with it.
    notify(`${label} failed: ${String(e)}`, 'error');
  }
}

let seeded = false;

/** Idempotent; called from registerLspProviders (see the cycle note in monacoSetup). */
export function ensureEditorCommands(): void {
  if (seeded) return;
  seeded = true;
  registerCommands([
    {
      id: 'haru.organize-imports',
      title: 'Organize Imports',
      subtitle: 'Editor · LSP',
      keywords: ['organize', 'imports', 'sort', 'tidy', 'lsp', 'source action'],
      icon: makeIcon(SortByUp01Icon),
      mode: 'global',
      run: () => runSourceAction('Organize Imports', ORGANIZE_IMPORTS_MATCHER, 'cursor'),
    },
    {
      id: 'haru.extract-function',
      title: 'Extract Function',
      subtitle: 'Editor · LSP',
      keywords: ['extract', 'function', 'refactor', 'lift out', 'lsp'],
      icon: makeIcon(HierarchySquare02Icon),
      mode: 'global',
      run: () => runSourceAction('Extract Function', EXTRACT_FUNCTION_MATCHER, 'selection-required'),
    },
    {
      id: 'haru.inline-function',
      title: 'Inline Function',
      subtitle: 'Editor · LSP',
      keywords: ['inline', 'function', 'method', 'refactor', 'lsp'],
      icon: makeIcon(HierarchySquare03Icon),
      mode: 'global',
      run: () => runSourceAction('Inline Function', INLINE_FUNCTION_MATCHER, 'cursor'),
    },
    {
      id: 'haru.open-hierarchy',
      title: 'Show Call Hierarchy',
      subtitle: 'Editor · LSP',
      keywords: ['hierarchy', 'callers', 'callees', 'who calls', 'type hierarchy', 'subtypes', 'supertypes', 'lsp'],
      icon: makeIcon(HierarchySquare05Icon),
      mode: 'global',
      run: () => openHierarchy(),
    },
    {
      id: 'haru.select-line',
      title: 'Select Line',
      subtitle: 'Editor · Selection',
      shortcut: 'alt+l',
      keywords: ['select', 'line', 'whole line', 'newline', 'selection'],
      icon: makeIcon(SelectLineIcon),
      mode: 'global',
      run: () => runSelectLine(),
    },
    {
      id: 'haru.expand-selection',
      title: 'Expand Selection',
      subtitle: 'Editor · Selection',
      shortcut: 'ctrl+l',
      keywords: ['expand', 'selection', 'grow', 'line', 'whole line', 'selection'],
      icon: makeIcon(ExpandSelectionIcon),
      mode: 'global',
      run: () => runExpandSelection(),
    },
  ] satisfies HaruCommand[]);
}

/** Exported for the tests that assert the ids the palette will show. */
export const EDITOR_SOURCE_ACTION_COMMANDS = [
  'haru.organize-imports',
  'haru.extract-function',
  'haru.inline-function',
] as const;

/** Exported for the tests that assert the palette's hierarchy entry is reachable. */
export const EDITOR_HIERARCHY_COMMAND = 'haru.open-hierarchy' as const;

/** Exported for the tests that assert the palette's selection entries + chords. */
export const EDITOR_SELECTION_COMMANDS = ['haru.select-line', 'haru.expand-selection'] as const;
