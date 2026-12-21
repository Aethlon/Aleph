// Seed commands for the HARU command palette. Every command here is verified
// against existing store APIs / window events - nothing aspirational.
//
// Save Active File is intentionally absent: saving lives inside the Monaco
// surface's own Ctrl+S binding, which already reaches the active editor.
//
// Run Active File is intentionally absent: fs_run_file needs a live PTY id,
// which only the terminal panel owns. `haru.run-active-file-in-terminal` uses
// the haru:run-in-pty channel instead and works from the editor context menu
// and the palette alike.

import type { ComponentType } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  TerminalIcon,
  TerminalWindowIcon as CommandLineIcon,
  ChatCircleIcon as Message01Icon,
  ChatCircleDotsIcon as AiChat01Icon,
  FolderIcon as Folder01Icon,
  GitBranchIcon,
  GitDiffIcon as GitCompareIcon,
  GitPullRequestIcon,
  ClockIcon as Clock01Icon,
  GearIcon as Settings02Icon,
  KeyboardIcon,
  PaintBrushIcon as PaintBoardIcon,
  PlusIcon as Add01Icon,
  ChatCircleIcon as Message02Icon,
  CodeIcon as SourceCodeIcon,
  ArrowClockwiseIcon as Refresh01Icon,
  CopyIcon as Copy01Icon,
  FileCodeIcon,
  LinkIcon as Link01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  ArrowLeftIcon as ArrowLeft01Icon,
  XIcon as Cancel01Icon,
  SortAscendingIcon as SortByUp01Icon,
  SortDescendingIcon as SortByDown01Icon,
  TextAaIcon as CaseUpperIcon,
  TextAaIcon as CaseLowerIcon,
  ChatCircleIcon as Comment01Icon,
  MagnifyingGlassIcon as Search01Icon,
  BugIcon as Bug01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  StackIcon as Layers01Icon,
  EyeIcon as ViewIcon,
  CodeIcon,
  ArrowsOutIcon as Maximize01Icon,
  ArrowsInIcon as Minimize01Icon,
  LayoutIcon as Layout01Icon,
  MagicWandIcon as MagicWand01Icon,
  TextTIcon as TextIcon,
  StackIcon as ServerStack01Icon,
  FlagIcon as Flag01Icon,
  TestTubeIcon as TestTube01Icon,
  CubeIcon as ContainerIcon,
  ChartLineIcon as ChartLineData01Icon,
  BookmarkSimpleIcon as Bookmark01Icon,
  DatabaseIcon as Database02Icon,
  BookOpenIcon as BookOpen01Icon,
  CloudIcon as CloudServerIcon,
} from '@phosphor-icons/react';
import {
  registerCommands,
  getCommandRuntime,
  type CommandIconProps,
  type HaruCommand,
} from './registry';
import { openAgentWindow, emitToAgentWindow, XW_EVENTS } from '../windowAgent';
import { requestSettingsTab } from '../../packages/settings/settingsNav';
import { EDITOR_ZOOM_RESET } from '../editor/editorSettings';
import type { EditorSettingsState } from '../editor/editorSettings';
import { DEFAULT_SHORTCUTS } from '../keybindings/defaults';
import type { KeyboardShortcuts } from '../../store/types';

type HugeIconDef = Parameters<typeof PhosphorIcon>[0]['icon'];

function makeIcon(ic: HugeIconDef): ComponentType<CommandIconProps> {
  return function CommandIcon({ size = 14, color = 'currentColor', strokeWidth = 1.5 }) {
    return <PhosphorIcon icon={ic} size={size} color={color} strokeWidth={strokeWidth} />;
  };
}

function isTextFilePath(path: string | null | undefined): path is string {
  return !!path && !path.startsWith('view:') && !path.startsWith('clip:');
}

/** Active text-editor tab path, or null when no real file tab is focused. */
async function activeTextPath(): Promise<string | null> {
  const { useStore } = await import('../../store');
  const st = useStore.getState();
  return isTextFilePath(st.slidePanelActiveTab) ? st.slidePanelActiveTab : null;
}

async function notify(message: string, type: 'info' | 'error' | 'success' = 'info'): Promise<void> {
  const { useStore } = await import('../../store');
  useStore.getState().addNotification(message, type);
}

// -- Active-editor helpers (lazy monaco access for editor commands) ----------

// getEditors() is typed readonly ICodeEditor[] in monaco 0.56 - sufficient
// for selection/model access; no standalone-only APIs are used here.
type MonacoEditorInstance = import('monaco-editor').editor.ICodeEditor;

/** First registered Monaco editor instance, or null when none is open. */
async function activeMonacoEditor(): Promise<MonacoEditorInstance | null> {
  // Namespace import, NOT `{ default: monaco }`: monaco-editor's ESM entry
  // (exports["."].import ? esm/vs/index.js) has named exports only, so
  // `default` is undefined in a production Rollup build and only appears to
  // work in dev because Vite's dep pre-bundler synthesizes it from the CJS
  // `main` field.
  const monaco = await import('monaco-editor');
  return monaco.editor.getEditors()[0] ?? null;
}

/** Run a core editor action by id, with a friendly no-op notification. */
async function runEditorAction(actionId: string, label: string): Promise<void> {
  const ed = await activeMonacoEditor();
  if (!ed) {
    await notify(`No active editor - cannot ${label.toLowerCase()}.`, 'error');
    return;
  }
  const action = ed.getAction(actionId);
  if (!action) {
    await notify(`${label} is unavailable for this document.`, 'error');
    return;
  }
  await action.run();
}

type ActiveSessionWindow = Window & { __haruActiveSession?: string | null };

/**
 * Flip a persisted editor setting and report the new state. Refuses when the
 * active tab is not a text file, so the palette never toggles something with no
 * visible consumer.
 */
async function toggleEditorSetting(
  label: string,
  apply: (s: EditorSettingsState) => boolean,
  mutate: (s: EditorSettingsState) => void,
): Promise<void> {
  const path = await activeTextPath();
  if (!path) {
    await notify('No text file tab is active.', 'error');
    return;
  }
  const { useEditorSettings } = await import('../editor/editorSettings');
  mutate(useEditorSettings.getState());
  const next = apply(useEditorSettings.getState());
  await notify(`${label} ${next ? 'on' : 'off'}`, 'success');
}

/**
 * Run a task in a VISIBLE terminal tab named `Task: <label>` (the programmatic
 * path used by TerminalPanel itself): createTerminalTab makes the tab active
 * + visible, TerminalPanel mounts a TerminalInstance which creates the real
 * zed_terminal PTY, and its onSessionReady callback exposes the PTY id via
 * `window.__haruActiveSession` — we poll for that id flipping from the old
 * value, then hand it to tasks_run so the backend injects the command line.
 * Falls back to a backend-managed headless session (tasks_run without an id)
 * if no PTY shows up within the timeout - never a silent dead end.
 */
export async function runTaskInVisibleTab(projectRoot: string, label: string, shell?: string | null): Promise<void> {
  const { useStore } = await import('../../store');
  const st = useStore.getState();

  const win = window as unknown as ActiveSessionWindow;
  const previousPtyId = win.__haruActiveSession ?? null;

  await st.createTerminalTab(projectRoot, `Task: ${label}`, shell ?? undefined);

  let sessionId: string | null = null;
  const deadline = Date.now() + 8000;
  while (Date.now() < deadline) {
    const current = win.__haruActiveSession ?? null;
    if (current && current !== previousPtyId) {
      sessionId = current;
      break;
    }
    await new Promise<void>((resolve) => setTimeout(resolve, 60));
  }

  const { tasksRun } = await import('../api/tasks');
  try {
    await tasksRun(projectRoot, label, sessionId ?? undefined);
    if (sessionId) {
      await notify(`Task "${label}" running in terminal`, 'success');
    } else {
      await notify(`Task "${label}" started in a background session (no terminal attached)`, 'info');
    }
  } catch (e) {
    await notify(`Task "${label}" failed: ${String(e)}`, 'error');
  }
}

const HARU_COMMANDS: HaruCommand[] = [
  {
    id: 'haru.toggle-terminal',
    title: 'Toggle Terminal',
    subtitle: 'Panel',
    keywords: ['terminal', 'console', 'shell', 'bottom', 'dock', 'show', 'hide'],
    icon: makeIcon(CommandLineIcon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      st.setTerminalVisible(!st.terminalVisible);
    },
  },
  {
    id: 'haru.toggle-chat-panel',
    title: 'Toggle Chat Panel',
    subtitle: 'Panel',
    keywords: ['chat', 'right', 'panel', 'assistant', 'ai', 'haru', 'show', 'hide'],
    icon: makeIcon(Message01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      st.setRightPanelOpen(!st.rightPanelOpen);
    },
  },
  {
    id: 'haru.toggle-file-tree',
    title: 'Toggle File Tree Panel',
    subtitle: 'Sidebar',
    keywords: ['file', 'tree', 'explorer', 'files', 'sidebar', 'show', 'hide'],
    icon: makeIcon(Folder01Icon),
    mode: 'global',
    run: () => {
      getCommandRuntime().toggleSidePanel?.('files');
    },
  },
  {
    id: 'haru.toggle-git-panel',
    title: 'Toggle Git Panel',
    subtitle: 'Sidebar',
    keywords: ['git', 'branch', 'changes', 'sidebar', 'source control', 'show', 'hide'],
    icon: makeIcon(GitBranchIcon),
    mode: 'global',
    run: () => {
      getCommandRuntime().toggleSidePanel?.('git');
    },
  },
  {
    id: 'haru.open-settings',
    title: 'Open Settings',
    subtitle: 'App',
    keywords: ['settings', 'preferences', 'options', 'config'],
    icon: makeIcon(Settings02Icon),
    mode: 'global',
    run: () => {
      window.dispatchEvent(new CustomEvent('haru:open-settings'));
    },
  },
  {
    id: 'haru.open-todo-explorer',
    title: 'Show TODO / FIXME',
    subtitle: 'Navigation',
    keywords: ['todo', 'fixme', 'hack', 'xxx', 'markers', 'comments', 'tasks'],
    icon: makeIcon(Flag01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      useStore.getState().openViewTab('todos', 'TODO / FIXME');
    },
  },
  {
    id: 'haru.open-test-explorer',
    title: 'Open Test Explorer',
    subtitle: 'Testing',
    keywords: ['test', 'tests', 'vitest', 'pytest', 'cargo test', 'runner'],
    icon: makeIcon(TestTube01Icon),
    mode: 'global',
    hidden: true,
    run: async () => {
      const { useStore } = await import('../../store');
      useStore.getState().openViewTab('testing', 'Tests');
    },
  },
  {
    id: 'haru.open-docker-explorer',
    title: 'Open Docker Explorer',
    subtitle: 'DevOps',
    keywords: ['docker', 'container', 'image', 'volume', 'compose'],
    icon: makeIcon(ContainerIcon),
    mode: 'global',
    run: async () => {
      const { isBuiltinToolEnabled } = await import('../builtinTools');
      if (!isBuiltinToolEnabled('docker')) return;
      window.dispatchEvent(new CustomEvent('haru:open-tool-view', { detail: { id: 'docker' } }));
    },
  },
  {
    id: 'haru.open-database',
    title: 'Open Database Explorer',
    subtitle: 'Database',
    keywords: ['database', 'sqlite', 'sql', 'query', 'schema', 'table'],
    icon: makeIcon(Database02Icon),
    mode: 'global',
    run: async () => {
      const { isBuiltinToolEnabled } = await import('../builtinTools');
      if (!isBuiltinToolEnabled('database')) return;
      window.dispatchEvent(new CustomEvent('haru:open-tool-view', { detail: { id: 'database' } }));
    },
  },
  {
    id: 'haru.open-devops',
    title: 'Open DevOps Cockpit',
    subtitle: 'DevOps',
    keywords: ['devops', 'github actions', 'ci', 'ssh', 'sftp', 'tunnel', 'port forwarding', 'environment'],
    icon: makeIcon(CloudServerIcon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      useStore.getState().openViewTab('devops', 'DevOps');
    },
  },
  {
    id: 'haru.open-resource-monitor',
    title: 'Open Resource Monitor',
    subtitle: 'Monitoring',
    keywords: ['resources', 'memory', 'cpu', 'sessions', 'monitor', 'metrics'],
    icon: makeIcon(ChartLineData01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      useStore.getState().openViewTab('monitoring', 'Resource monitor');
    },
  },
  {
    id: 'haru.new-scratchpad',
    title: 'Scratchpad: New Buffer',
    subtitle: 'Productivity',
    keywords: ['scratch', 'scratchpad', 'notes', 'buffer', 'untitled'],
    icon: makeIcon(TextIcon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const stamp = Date.now().toString(36);
      const path = `clip:scratchpad-${stamp}.md`;
      useStore.setState((s) => ({
        slidePanelOpen: true,
        slidePanelTabs: [
          ...s.slidePanelTabs,
          { path, name: `Scratchpad ${stamp.slice(-4)}`, kind: 'text' as const, content: '# Scratchpad\n\n' },
        ],
        slidePanelActiveTab: path,
      }));
    },
  },
  {
    id: 'haru.ai-explain-selection',
    title: 'AI: Explain Selection',
    subtitle: 'Editor AI',
    keywords: ['ai', 'explain', 'understand', 'what does', 'selection'],
    icon: makeIcon(BookOpen01Icon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'explain' } })),
  },
  {
    id: 'haru.ai-refactor-selection',
    title: 'AI: Refactor Selection',
    subtitle: 'Editor AI',
    keywords: ['ai', 'refactor', 'rewrite', 'improve', 'selection'],
    icon: makeIcon(CodeIcon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'refactor' } })),
  },
  {
    id: 'haru.ai-generate-tests',
    title: 'AI: Generate Tests',
    subtitle: 'Editor AI',
    keywords: ['ai', 'test', 'tests', 'generate', 'coverage'],
    icon: makeIcon(TestTube01Icon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'tests' } })),
  },
  {
    id: 'haru.ai-generate-docs',
    title: 'AI: Generate Documentation',
    subtitle: 'Editor AI',
    keywords: ['ai', 'docs', 'documentation', 'comments', 'jsdoc', 'docstring'],
    icon: makeIcon(TextIcon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'docs' } })),
  },
  {
    id: 'haru.ai-edit-selection',
    title: 'AI: Edit with AI…',
    subtitle: 'Editor AI',
    keywords: ['ai', 'edit', 'inline', 'change', 'selection', 'rewrite'],
    icon: makeIcon(MagicWand01Icon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'inline' } })),
  },
  {
    id: 'haru.ai-complete',
    title: 'AI: Complete at Cursor',
    subtitle: 'Editor AI',
    keywords: ['ai', 'complete', 'completion', 'continue', 'inline'],
    icon: makeIcon(MagicWand01Icon),
    mode: 'global',
    run: () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'completion' } })),
  },
  {
    id: 'haru.toggle-bookmark',
    title: 'Toggle Bookmark',
    subtitle: 'Navigation',
    keywords: ['bookmark', 'mark', 'line', 'pin'],
    icon: makeIcon(Bookmark01Icon),
    mode: 'global',
    run: async () => {
      const { getActiveEditorCursor } = await import('../../hooks/useEditorStatus');
      const { useBookmarkStore } = await import('../../store/bookmarkStore');
      const cursor = getActiveEditorCursor();
      if (!cursor) {
        await notify('Open a file and place the caret on a line first.', 'info');
        return;
      }
      useBookmarkStore.getState().toggle(cursor.path, cursor.line);
    },
  },
  {
    id: 'haru.show-bookmarks',
    title: 'Show Bookmarks',
    subtitle: 'Navigation',
    keywords: ['bookmark', 'marks', 'list', 'pins'],
    icon: makeIcon(Bookmark01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      useStore.getState().openViewTab('bookmarks', 'Bookmarks');
    },
  },
  {
    id: 'haru.next-bookmark',
    title: 'Go to Next Bookmark',
    subtitle: 'Navigation',
    keywords: ['bookmark', 'next', 'jump', 'mark'],
    icon: makeIcon(ArrowRight01Icon),
    mode: 'global',
    run: async () => {
      const { getActiveEditorCursor } = await import('../../hooks/useEditorStatus');
      const { useBookmarkStore, normalizeBookmarkPath } = await import('../../store/bookmarkStore');
      const cursor = getActiveEditorCursor();
      const bookmarks = useBookmarkStore.getState().bookmarks;
      const entries = Object.entries(bookmarks).sort(([a], [b]) => a.localeCompare(b));
      if (entries.length === 0) return;
      const path = cursor ? normalizeBookmarkPath(cursor.path) : '';
      const current = cursor?.line ?? 0;
      const own = bookmarks[path] ?? [];
      let targetPath = path;
      let targetLine = own.find((line) => line > current);
      if (!targetLine) {
        const idx = entries.findIndex(([p]) => p === path);
        const next = entries[(idx + 1) % entries.length];
        targetPath = next?.[0] ?? entries[0][0];
        targetLine = next?.[1][0] ?? entries[0][1][0];
      }
      if (!targetPath || !targetLine) return;
      const { useStore } = await import('../../store');
      void (async () => {
        try { await useStore.getState().openFile(targetPath); } catch { /* already open */ }
        window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path: targetPath, line: targetLine, column: 1 } }));
      })();
    },
  },
  {
    id: 'haru.prev-bookmark',
    title: 'Go to Previous Bookmark',
    subtitle: 'Navigation',
    keywords: ['bookmark', 'previous', 'jump', 'mark'],
    icon: makeIcon(ArrowLeft01Icon),
    mode: 'global',
    run: async () => {
      const { getActiveEditorCursor } = await import('../../hooks/useEditorStatus');
      const { useBookmarkStore, normalizeBookmarkPath } = await import('../../store/bookmarkStore');
      const cursor = getActiveEditorCursor();
      const bookmarks = useBookmarkStore.getState().bookmarks;
      const entries = Object.entries(bookmarks).sort(([a], [b]) => a.localeCompare(b));
      if (entries.length === 0) return;
      const path = cursor ? normalizeBookmarkPath(cursor.path) : '';
      const current = cursor?.line ?? Number.MAX_SAFE_INTEGER;
      const own = bookmarks[path] ?? [];
      let targetPath = path;
      let targetLine = [...own].reverse().find((line) => line < current);
      if (!targetLine) {
        const idx = entries.findIndex(([p]) => p === path);
        const prevIndex = idx < 0 ? entries.length - 1 : (idx - 1 + entries.length) % entries.length;
        const prev = entries[prevIndex];
        targetPath = prev[0];
        targetLine = prev[1][prev[1].length - 1];
      }
      if (!targetPath || !targetLine) return;
      const { useStore } = await import('../../store');
      void (async () => {
        try { await useStore.getState().openFile(targetPath); } catch { /* already open */ }
        window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path: targetPath, line: targetLine, column: 1 } }));
      })();
    },
  },
  {
    id: 'haru.change-theme',
    title: 'Change Theme',
    subtitle: 'Appearance',
    keywords: ['theme', 'color', 'appearance', 'dark', 'light', 'picker'],
    icon: makeIcon(PaintBoardIcon),
    mode: 'global',
    run: () => {
      getCommandRuntime().openThemePicker?.();
    },
  },
  {
    id: 'haru.new-session',
    title: 'New Session',
    subtitle: 'Chat',
    keywords: ['new', 'session', 'chat', 'task', 'tab'],
    icon: makeIcon(AiChat01Icon),
    mode: 'global',
    run: () => {
      void openAgentWindow().then((ok) => {
        if (ok) void emitToAgentWindow(XW_EVENTS.newConversation);
      });
    },
  },
  {
    id: 'haru.toggle-agents-view',
    title: 'Toggle Crew Console',
    subtitle: 'View · Crew',
    keywords: ['crew', 'agents', 'orbit', 'console', 'sub-agents', 'pipelines', 'dag', 'swarm', 'world'],
    icon: makeIcon(CommentAdd01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      const path = 'view:agents';
      // Toggle semantics: closing the active view tab collapses the console back
      // into the tab strip instead of leaving an empty centre stage.
      if (st.slidePanelActiveTab === path) {
        st.closeSlidePanelTab(path);
        return;
      }
      st.openViewTab('agents', 'Crew');
    },
  },
  {
    id: 'haru.open-agent-workspace',
    title: 'Open Crew Workspace',
    subtitle: 'Window',
    keywords: ['crew', 'agent', 'window', 'standalone', 'detached', 'chat'],
    icon: makeIcon(Layers01Icon),
    mode: 'global',
    run: async () => {
      const ok = await openAgentWindow();
      if (!ok) await notify('Could not open the Crew workspace.', 'error');
    },
  },
  {
    id: 'haru.focus-input',
    title: 'Focus Chat Input',
    subtitle: 'Chat',
    keywords: ['focus', 'input', 'prompt', 'composer', 'chat'],
    icon: makeIcon(Message02Icon),
    mode: 'global',
    run: () => {
      window.dispatchEvent(new CustomEvent('haru:focus-input'));
    },
  },
  {
    id: 'haru.new-terminal-tab',
    title: 'New Terminal Tab',
    subtitle: 'Terminal',
    keywords: ['terminal', 'new', 'tab', 'shell', 'pty'],
    icon: makeIcon(TerminalIcon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      await useStore.getState().createTerminalTab();
    },
  },
  {
    id: 'haru.format-document',
    title: 'Format Document',
    subtitle: 'Editor · LSP',
    keywords: ['format', 'document', 'prettier', 'lsp', 'beautify', 'indent'],
    icon: makeIcon(SourceCodeIcon),
    mode: 'global',
    run: async () => {
      const path = await activeTextPath();
      if (!path) {
        await notify('No text file tab is active.', 'error');
        return;
      }
      const name = path.split(/[/\\]/).pop() ?? '';
      // Dynamic imports: monacoSetup is already loaded whenever an editor is
      // open, so this resolves from cache and never bloats the palette bundle.
      // monaco must be the namespace object - its ESM entry has no default.
      const [monaco, { extForName }, { pathToUri }, { getLspClient }] =
        await Promise.all([
          import('monaco-editor'),
          import('../editor/monacoSetup'),
          import('../editor/monacoSetup'),
          import('../lsp/lspClient'),
        ]);
      const model = monaco.editor.getModel(monaco.Uri.parse(pathToUri(path)));
      if (!model) {
        await notify('Document is not open in an editor.', 'error');
        return;
      }
      const edits = (await getLspClient().formatDocument(extForName(name), pathToUri(path))) as {
        range: { start: { line: number; character: number }; end: { line: number; character: number } };
        newText: string;
      }[];
      if (!Array.isArray(edits) || edits.length === 0) {
        await notify('Nothing to format - no LSP edits returned.', 'info');
        return;
      }
      model.pushEditOperations(
        [],
        edits.map((e) => ({
          range: new monaco.Range(
            e.range.start.line + 1,
            e.range.start.character + 1,
            e.range.end.line + 1,
            e.range.end.character + 1,
          ),
          text: e.newText,
        })),
        () => null,
      );
      await notify(`Formatted ${name}`, 'success');
    },
  },
  {
    id: 'haru.next-editor-tab',
    title: 'Next Editor Tab',
    subtitle: 'Editor',
    keywords: ['next', 'tab', 'editor', 'switch'],
    icon: makeIcon(ArrowRight01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      if (st.slidePanelTabs.length < 2) return;
      const idx = st.slidePanelTabs.findIndex((t) => t.path === st.slidePanelActiveTab);
      const next = st.slidePanelTabs[(idx + 1) % st.slidePanelTabs.length];
      st.setSlidePanelActiveTab(next.path);
    },
  },
  {
    id: 'haru.previous-editor-tab',
    title: 'Previous Editor Tab',
    subtitle: 'Editor',
    keywords: ['previous', 'prev', 'tab', 'editor', 'switch'],
    icon: makeIcon(ArrowLeft01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      if (st.slidePanelTabs.length < 2) return;
      const idx = st.slidePanelTabs.findIndex((t) => t.path === st.slidePanelActiveTab);
      const prevIdx = (idx - 1 + st.slidePanelTabs.length) % st.slidePanelTabs.length;
      st.setSlidePanelActiveTab(st.slidePanelTabs[prevIdx].path);
    },
  },
  {
    id: 'haru.close-editor-tab',
    title: 'Close Editor Tab',
    subtitle: 'Editor',
    keywords: ['close', 'tab', 'editor', 'file'],
    icon: makeIcon(Cancel01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      if (st.slidePanelActiveTab) st.closeSlidePanelTab(st.slidePanelActiveTab);
    },
  },
  {
    id: 'haru.reload-window',
    title: 'Reload Window',
    subtitle: 'App',
    keywords: ['reload', 'refresh', 'restart', 'window'],
    icon: makeIcon(Refresh01Icon),
    mode: 'global',
    run: () => {
      window.location.reload();
    },
  },
  {
    id: 'haru.copy-active-file-path',
    title: 'Copy Active File Path',
    subtitle: 'Editor',
    keywords: ['copy', 'path', 'file', 'clipboard'],
    icon: makeIcon(Copy01Icon),
    mode: 'global',
    run: async () => {
      const path = await activeTextPath();
      if (!path) {
        await notify('No text file tab is active.', 'error');
        return;
      }
      await navigator.clipboard.writeText(path);
      await notify('Path copied to clipboard', 'success');
    },
  },
  {
    id: 'haru.reveal-active-file-in-tree',
    title: 'Reveal Active File in Tree',
    subtitle: 'Sidebar',
    keywords: ['reveal', 'file', 'tree', 'explorer', 'show'],
    icon: makeIcon(FileCodeIcon),
    mode: 'global',
    run: async () => {
      const path = await activeTextPath();
      if (!path) {
        await notify('No text file tab is active.', 'error');
        return;
      }
      window.dispatchEvent(new CustomEvent('haru:open-file-tree'));
    },
  },
  {
    id: 'haru.open-project-folder',
    title: 'Open Project Folder…',
    subtitle: 'Workspace',
    keywords: ['open', 'project', 'folder', 'workspace', 'directory'],
    icon: makeIcon(Link01Icon),
    mode: 'global',
    run: async () => {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const sel = await open({ directory: true, multiple: false, title: 'Select Workspace' });
      if (!sel || typeof sel !== 'string') return;
      const { useHaruStore } = await import('../../store/haruStore');
      const hs = useHaruStore.getState();
      const existing = hs.projects.find((x) => x.path === sel);
      if (existing) {
        await hs.selectProject(existing);
      } else {
        const project = await hs.addProject(sel);
        await hs.selectProject(project);
      }
    },
  },
  {
    id: 'haru.add-project-folder',
    title: 'Add Project Folder…',
    subtitle: 'Workspace',
    keywords: ['add', 'project', 'folder', 'workspace', 'directory'],
    icon: makeIcon(Add01Icon),
    mode: 'global',
    run: async () => {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const sel = await open({ directory: true, multiple: false, title: 'Add Workspace' });
      if (!sel || typeof sel !== 'string') return;
      const { useHaruStore } = await import('../../store/haruStore');
      const hs = useHaruStore.getState();
      await hs.addProject(sel);
      await notify('Project added to your workspaces', 'success');
    },
  },
  // -- Tasks (.haru/tasks.json) ---------------------------------------------
  {
    id: 'haru.tasks-run',
    title: 'Tasks: Run Task…',
    subtitle: 'Tasks',
    keywords: ['tasks', 'run', 'task', 'build', 'test', '.haru'],
    icon: makeIcon(CommandLineIcon),
    mode: 'global',
    run: async () => {
      const { useHaruStore } = await import('../../store/haruStore');
      const root = useHaruStore.getState().currentProject?.path;
      if (!root) {
        await notify('Open a project first - tasks are stored per-project.', 'error');
        return;
      }
      const { tasksLoad } = await import('../api/tasks');
      let tasks;
      try {
        tasks = await tasksLoad(root);
      } catch (e) {
        await notify(`Failed to load .haru/tasks.json: ${String(e)}`, 'error');
        return;
      }
      if (!Array.isArray(tasks) || tasks.length === 0) {
        await notify(
          'No tasks found. Create .haru/tasks.json in the project root (try "Tasks: Edit tasks.json").',
          'info',
        );
        return;
      }
      if (tasks.length === 1) {
        await runTaskInVisibleTab(root, tasks[0].label, tasks[0].shell);
        return;
      }
      // Second-level choice: the palette has no nested picker yet, so hand
      // the list to a picker UI via this event. Picker integration pending —
      // until it renders, consumers can call runTaskInVisibleTab / tasksRun
      // directly with a chosen label.
      window.dispatchEvent(
        new CustomEvent('haru:tasks-pick', { detail: { tasks, projectRoot: root } }),
      );
      await notify(`${tasks.length} tasks available - picker pending integration`, 'info');
    },
  },
  {
    id: 'haru.tasks-edit',
    title: 'Tasks: Edit tasks.json',
    subtitle: 'Tasks',
    keywords: ['tasks', 'edit', 'tasks.json', '.haru', 'config'],
    icon: makeIcon(FileCodeIcon),
    mode: 'global',
    run: async () => {
      const { useHaruStore } = await import('../../store/haruStore');
      const root = useHaruStore.getState().currentProject?.path;
      if (!root) {
        await notify('Open a project first - tasks are stored per-project.', 'error');
        return;
      }
      const { ensureTasksFile } = await import('../api/tasks');
      try {
        const file = await ensureTasksFile(root);
        const { useStore } = await import('../../store');
        await useStore.getState().openFile(file);
        await notify('Opened .haru/tasks.json', 'success');
      } catch (e) {
        await notify(`Failed to open tasks.json: ${String(e)}`, 'error');
      }
    },
  },

  // -- Editor line/case commands (verified monaco core action ids) -----------
  {
    id: 'haru.sort-lines-ascending',
    title: 'Sort Lines Ascending',
    subtitle: 'Editor',
    keywords: ['sort', 'lines', 'ascending', 'order', 'alphabetical'],
    icon: makeIcon(SortByUp01Icon),
    mode: 'global',
    run: () => runEditorAction('editor.action.sortLinesAscending', 'Sort Lines Ascending'),
  },
  {
    id: 'haru.sort-lines-descending',
    title: 'Sort Lines Descending',
    subtitle: 'Editor',
    keywords: ['sort', 'lines', 'descending', 'order', 'reverse'],
    icon: makeIcon(SortByDown01Icon),
    mode: 'global',
    run: () => runEditorAction('editor.action.sortLinesDescending', 'Sort Lines Descending'),
  },
  {
    id: 'haru.join-lines',
    title: 'Join Lines',
    subtitle: 'Editor',
    keywords: ['join', 'lines', 'merge', 'collapse'],
    icon: makeIcon(SourceCodeIcon),
    mode: 'global',
    run: () => runEditorAction('editor.action.joinLines', 'Join Lines'),
  },
  {
    id: 'haru.transform-uppercase',
    title: 'Transform to Uppercase',
    subtitle: 'Editor',
    keywords: ['transform', 'upper', 'uppercase', 'case', 'capitalize'],
    icon: makeIcon(CaseUpperIcon),
    mode: 'global',
    run: () => runEditorAction('editor.action.transformToUppercase', 'Transform to Uppercase'),
  },
  {
    id: 'haru.transform-lowercase',
    title: 'Transform to Lowercase',
    subtitle: 'Editor',
    keywords: ['transform', 'lower', 'lowercase', 'case'],
    icon: makeIcon(CaseLowerIcon),
    mode: 'global',
    run: () => runEditorAction('editor.action.transformToLowercase', 'Transform to Lowercase'),
  },
  {
    id: 'haru.toggle-line-comment',
    title: 'Toggle Line Comment',
    subtitle: 'Editor',
    keywords: ['comment', 'toggle', 'line', 'uncomment'],
    icon: makeIcon(Comment01Icon),
    mode: 'global',
    run: () => runEditorAction('editor.action.commentLine', 'Toggle Line Comment'),
  },
  {
    id: 'haru.surround-selection',
    title: 'Surround Selection With Pair',
    subtitle: 'Editor',
    keywords: ['surround', 'wrap', 'brackets', 'quotes', 'parentheses', 'selection'],
    icon: makeIcon(SourceCodeIcon),
    mode: 'global',
    run: async () => {
      const ed = await activeMonacoEditor();
      if (!ed) {
        await notify('No active editor.', 'error');
        return;
      }
      const selection = ed.getSelection();
      const model = ed.getModel();
      if (!selection || !model || selection.isEmpty()) {
        await notify('Select some text to surround first.', 'error');
        return;
      }
      // Each invocation cycles to the next pair so one palette entry covers all.
      const pair = SURROUND_PAIRS[surroundCursor % SURROUND_PAIRS.length];
      surroundCursor += 1;
      const startOffset = model.getOffsetAt(selection.getStartPosition());
      const text = model.getValueInRange(selection);
      ed.executeEdits('haru-surround', [
        { range: selection, text: `${pair.open}${text}${pair.close}`, forceMoveMarkers: true },
      ]);
      // Restore selection around the original (now inner) text.
      const newStart = model.getPositionAt(startOffset + pair.open.length);
      const newEnd = model.getPositionAt(startOffset + pair.open.length + text.length);
      const { Selection } = await import('monaco-editor');
      ed.setSelection(new Selection(newStart.lineNumber, newStart.column, newEnd.lineNumber, newEnd.column));
      await notify(`Wrapped selection in ${pair.label}`, 'success');
    },
  },
  {
    id: 'haru.toggle-git-blame',
    title: 'Toggle Git Blame Gutter',
    subtitle: 'Editor · Git',
    keywords: ['git', 'blame', 'gutter', 'annotations', 'toggle'],
    icon: makeIcon(GitBranchIcon),
    mode: 'global',
    run: async () => {
      const { useEditorSettings } = await import('../editor/editorSettings');
      const next = !useEditorSettings.getState().gitBlame;
      useEditorSettings.getState().setGitBlame(next);
      await notify(next ? 'Git blame gutter on' : 'Git blame gutter off', 'success');
    },
  },
  {
    id: 'haru.split-editor-right',
    title: 'Split Editor Right',
    subtitle: 'View · Editor',
    keywords: ['split', 'editor', 'pane', 'right', 'side-by-side'],
    icon: makeIcon(SourceCodeIcon),
    mode: 'global',
    run: async () => {
      const { splitEditorRight } = await import('../../store/terminalStore');
      const created = splitEditorRight();
      if (!created) await notify('Pane limit reached (4).', 'error');
    },
  },
  {
    id: 'haru.find-in-files',
    title: 'Find in Files',
    subtitle: 'Search · Workspace',
    keywords: ['search', 'find', 'replace', 'workspace', 'grep'],
    icon: makeIcon(Search01Icon),
    mode: 'global',
    run: async () => {
      const { useStore } = await import('../../store');
      const st = useStore.getState();
      st.setBottomDockTab('search');
      if (!st.terminalVisible) st.setTerminalVisible(true);
    },
  },
  {
    id: 'haru.start-debugging',
    title: 'Start Debugging',
    subtitle: 'Run · Debug',
    keywords: ['debug', 'run', 'launch', 'dap', 'breakpoint', 'f5'],
    icon: makeIcon(Bug01Icon),
    mode: 'global',
    hidden: true,
    run: async () => {
      const { startDebugging } = await import('../../store/debugStore');
      const ok = await startDebugging();
      if (!ok) await notify('Could not start a debug session for this file.', 'error');
    },
  },
  {
    id: 'haru.toggle-breakpoint',
    title: 'Toggle Breakpoint',
    subtitle: 'Run · Debug',
    keywords: ['debug', 'breakpoint', 'toggle', 'f9'],
    icon: makeIcon(Bug01Icon),
    mode: 'global',
    hidden: true,
    run: async () => {
      const { toggleBreakpointAtCurrentLine } = await import('../../store/debugStore');
      await toggleBreakpointAtCurrentLine();
    },
  },

  // -- Editor settings (persisted in lib/editor/editorSettings.ts) -----------
  {
    id: 'haru.toggle-minimap',
    title: 'Toggle Minimap',
    subtitle: 'Editor',
    keywords: ['minimap', 'overview', 'scrollbar', 'toggle', 'editor'],
    icon: makeIcon(ViewIcon),
    mode: 'global',
    run: () =>
      toggleEditorSetting(
        'Minimap',
        (s) => s.minimap,
        (s) => s.toggleMinimap(),
      ),
  },
  {
    id: 'haru.toggle-word-wrap',
    title: 'Toggle Word Wrap',
    subtitle: 'Editor',
    keywords: ['word', 'wrap', 'line', 'soft', 'toggle', 'editor'],
    icon: makeIcon(TextIcon),
    mode: 'global',
    run: () =>
      toggleEditorSetting(
        'Word wrap',
        (s) => s.wordWrap === 'on',
        (s) => s.toggleWordWrap(),
      ),
  },
  {
    id: 'haru.toggle-sticky-scroll',
    title: 'Toggle Sticky Scroll',
    subtitle: 'Editor',
    keywords: ['sticky', 'scroll', 'scope', 'breadcrumb', 'toggle'],
    icon: makeIcon(Layout01Icon),
    mode: 'global',
    run: () =>
      toggleEditorSetting(
        'Sticky scroll',
        (s) => s.stickyScroll,
        (s) => s.setStickyScroll(!s.stickyScroll),
      ),
  },
  {
    id: 'haru.toggle-inlay-hints',
    title: 'Toggle Inlay Hints',
    subtitle: 'Editor · LSP',
    keywords: ['inlay', 'hint', 'annotation', 'type', 'lsp', 'toggle'],
    icon: makeIcon(MagicWand01Icon),
    mode: 'global',
    run: () =>
      toggleEditorSetting(
        'Inlay hints',
        (s) => s.inlayHints,
        (s) => s.setInlayHints(!s.inlayHints),
      ),
  },
  {
    id: 'haru.toggle-format-on-save',
    title: 'Toggle Format on Save',
    subtitle: 'Editor · LSP',
    keywords: ['format', 'save', 'prettier', 'lsp', 'toggle'],
    icon: makeIcon(SourceCodeIcon),
    mode: 'global',
    run: () =>
      toggleEditorSetting(
        'Format on save',
        (s) => s.formatOnSave,
        (s) => s.setFormatOnSave(!s.formatOnSave),
      ),
  },
  {
    id: 'haru.editor-zoom-in',
    title: 'Editor: Zoom In',
    subtitle: 'Editor',
    keywords: ['zoom', 'in', 'bigger', 'font', 'editor', 'ctrl plus'],
    icon: makeIcon(Maximize01Icon),
    mode: 'global',
    run: async () => {
      const { useEditorSettings } = await import('../editor/editorSettings');
      useEditorSettings.getState().zoomBy(1);
      await notify(`Editor zoom ${Math.round(useEditorSettings.getState().editorZoom * 100)}%`, 'success');
    },
  },
  {
    id: 'haru.editor-zoom-out',
    title: 'Editor: Zoom Out',
    subtitle: 'Editor',
    keywords: ['zoom', 'out', 'smaller', 'font', 'editor', 'ctrl minus'],
    icon: makeIcon(Minimize01Icon),
    mode: 'global',
    run: async () => {
      const { useEditorSettings } = await import('../editor/editorSettings');
      useEditorSettings.getState().zoomBy(-1);
      await notify(`Editor zoom ${Math.round(useEditorSettings.getState().editorZoom * 100)}%`, 'success');
    },
  },
  {
    id: 'haru.editor-zoom-reset',
    title: 'Editor: Reset Zoom',
    subtitle: 'Editor',
    keywords: ['zoom', 'reset', 'default', 'font', 'editor', 'ctrl 0'],
    icon: makeIcon(Refresh01Icon),
    mode: 'global',
    run: async () => {
      const { useEditorSettings } = await import('../editor/editorSettings');
      useEditorSettings.getState().setEditorZoom(EDITOR_ZOOM_RESET);
      await notify('Editor zoom reset to 100%', 'success');
    },
  },
  {
    id: 'haru.open-editor-settings',
    title: 'Open Editor Settings',
    subtitle: 'Editor',
    keywords: ['settings', 'editor', 'font', 'minimap', 'word wrap', 'preferences'],
    icon: makeIcon(CodeIcon),
    mode: 'global',
    run: () => {
      requestSettingsTab('editor');
      window.dispatchEvent(new CustomEvent('haru:open-settings'));
    },
  },
  {
    id: 'haru.open-keyboard-settings',
    title: 'Keyboard Shortcuts',
    subtitle: 'Preferences',
    keywords: ['keyboard', 'shortcut', 'keybinding', 'chord', 'hotkey', 'keys'],
    icon: makeIcon(KeyboardIcon),
    mode: 'global',
    run: () => {
      requestSettingsTab('keyboard');
      window.dispatchEvent(new CustomEvent('haru:open-settings'));
    },
  },
  {
    id: 'haru.open-lsp-settings',
    title: 'Language Servers (LSP)',
    subtitle: 'Preferences',
    keywords: ['lsp', 'language server', 'typescript', 'rust analyzer', 'gopls', 'taplo', 'install', 'manage'],
    icon: makeIcon(ServerStack01Icon),
    mode: 'global',
    run: () => {
      requestSettingsTab('lsp');
      window.dispatchEvent(new CustomEvent('haru:open-settings'));
    },
  },
  {
    id: 'haru.add-active-file-to-chat',
    title: 'Add Active File to Chat',
    subtitle: 'Editor · Chat',
    keywords: ['chat', 'attach', 'mention', 'context', 'file', 'agent'],
    icon: makeIcon(AiChat01Icon),
    mode: 'global',
    run: async () => {
      const path = await activeTextPath();
      if (!path) {
        await notify('No text file tab is active.', 'error');
        return;
      }
      const { addFileToChat } = await import('../../components/editor/editorActions');
      await addFileToChat(path);
    },
  },
  {
    id: 'haru.run-active-file-in-terminal',
    title: 'Run Active File in Terminal',
    subtitle: 'Editor · Terminal',
    keywords: ['run', 'execute', 'terminal', 'active file', 'script'],
    icon: makeIcon(TerminalIcon),
    mode: 'global',
    run: async () => {
      const path = await activeTextPath();
      if (!path) {
        await notify('No text file tab is active.', 'error');
        return;
      }
      const { runFileInTerminal } = await import('../../components/editor/editorActions');
      await runFileInTerminal(path);
    },
  },
  {
    id: 'haru.scm-open',
    title: 'Source Control: Open View',
    subtitle: 'Source Control · Git',
    keywords: ['scm', 'git', 'source control', 'commit graph', 'repositories', 'pr'],
    icon: makeIcon(GitBranchIcon),
    mode: 'global',
    run: async () => {
      const { useAgentWindowStore } = await import('../../agent-window/agentStore');
      useAgentWindowStore.getState().setView('scm');
      await openAgentWindow();
    },
  },
  {
    id: 'haru.scm-discover',
    title: 'Source Control: Discover Repositories',
    subtitle: 'Source Control · Git',
    keywords: ['scm', 'git', 'discover', 'scan', 'monorepo', 'submodule', 'worktree'],
    icon: makeIcon(GitBranchIcon),
    mode: 'global',
    run: async () => {
      const { useScmStore } = await import('../../agent-window/scm/scmStore');
      const { useAgentWindowStore } = await import('../../agent-window/agentStore');
      await useScmStore.getState().loadAll(true);
      useAgentWindowStore.getState().setView('scm');
      await openAgentWindow();
      await notify('Discovered Git repositories.', 'success');
    },
  },
  {
    id: 'haru.scm-pull-requests',
    title: 'Source Control: Open Pull Requests',
    subtitle: 'Source Control · GitHub & Origin',
    keywords: ['pull request', 'pr', 'github', 'origin', 'review', 'inbox'],
    icon: makeIcon(GitPullRequestIcon),
    mode: 'global',
    run: async () => {
      const { useScmStore } = await import('../../agent-window/scm/scmStore');
      const { useAgentWindowStore } = await import('../../agent-window/agentStore');
      useAgentWindowStore.getState().setView('scm');
      void useScmStore.getState().refreshPullRequests('open');
      await openAgentWindow();
    },
  },
  {
    id: 'haru.scm-settings',
    title: 'Source Control: Accounts & GitLens Settings',
    subtitle: 'Preferences',
    keywords: ['scm', 'git', 'github', 'origin', 'ssh', 'pat', 'oauth', 'gitlens', 'blame'],
    icon: makeIcon(Settings02Icon),
    mode: 'global',
    run: () => {
      requestSettingsTab('scm');
      window.dispatchEvent(new CustomEvent('haru:open-settings'));
    },
  },
  {
    id: 'haru.gitlens-toggle-inline-blame',
    title: 'GitLens: Toggle Inline Git Blame',
    subtitle: 'Editor · GitLens',
    keywords: ['git', 'blame', 'inline', 'gitlens', 'authorship'],
    icon: makeIcon(GitBranchIcon),
    mode: 'global',
    run: async () => {
      const { useEditorSettings } = await import('../editor/editorSettings');
      const st = useEditorSettings.getState();
      st.setGitInlineBlame(!st.gitInlineBlame);
      await notify(`Inline Git blame ${!st.gitInlineBlame ? 'disabled' : 'enabled'}`, 'info');
    },
  },
  {
    id: 'haru.gitlens-file-history',
    title: 'GitLens: View Active File History',
    subtitle: 'Editor · GitLens',
    keywords: ['git', 'history', 'file history', 'commits', 'gitlens'],
    icon: makeIcon(Clock01Icon),
    mode: 'global',
    run: () => {
      window.dispatchEvent(new CustomEvent('haru:gitlens-file-history'));
    },
  },
  {
    id: 'haru.gitlens-line-history',
    title: 'GitLens: View Line History',
    subtitle: 'Editor · GitLens',
    keywords: ['git', 'history', 'line history', 'selection', 'gitlens'],
    icon: makeIcon(Clock01Icon),
    mode: 'global',
    run: () => {
      window.dispatchEvent(new CustomEvent('haru:gitlens-line-history'));
    },
  },
  {
    id: 'haru.gitlens-compare-prev',
    title: 'GitLens: Compare Active File with Previous Revision',
    subtitle: 'Editor · GitLens',
    keywords: ['git', 'diff', 'compare', 'previous revision', 'head~1', 'gitlens'],
    icon: makeIcon(GitCompareIcon),
    mode: 'global',
    run: () => {
      window.dispatchEvent(new CustomEvent('haru:gitlens-prev-revision'));
    },
  },
  {
    id: 'haru.gitlens-compare-branches',
    title: 'GitLens: Compare Branches',
    subtitle: 'Source Control · GitLens',
    keywords: ['git', 'branch', 'compare', 'diff', 'gitlens'],
    icon: makeIcon(GitCompareIcon),
    mode: 'global',
    run: async () => {
      const { sandboxRoot } = await import('../api/files');
      const dir = sandboxRoot();
      if (!dir) {
        await notify('Open a repository first.', 'error');
        return;
      }
      const { useScmStore } = await import('../../agent-window/scm/scmStore');
      const { useAgentWindowStore } = await import('../../agent-window/agentStore');
      useScmStore.getState().openCompareInWorkspace(dir);
      useAgentWindowStore.getState().setView('scm');
      await openAgentWindow();
    },
  },
];

// Cycle state for haru.surround-selection - module-level on purpose so the
// palette "remembers" the last-used pair across invocations.
const SURROUND_PAIRS = [
  { label: 'parentheses', open: '(', close: ')' },
  { label: 'square brackets', open: '[', close: ']' },
  { label: 'curly braces', open: '{', close: '}' },
  { label: 'single quotes', open: "'", close: "'" },
  { label: 'double quotes', open: '"', close: '"' },
  { label: 'backticks', open: '`', close: '`' },
] as const;
let surroundCursor = 0;

/**
 * Command id -> the persisted shortcut key the shell actually binds.
 *
 * Only real bindings are listed: a command with no chord stays shortcut-less
 * rather than advertising a key nothing listens for. `KeyboardShortcutProvider`
 * resolves the live value; the registry keeps this default for display.
 */
const COMMAND_SHORTCUT_KEYS: Partial<Record<string, keyof KeyboardShortcuts>> = {
  'haru.toggle-terminal': 'toggleTerminal',
  'haru.toggle-chat-panel': 'toggleRightPanel',
  'haru.toggle-file-tree': 'toggleFileTree',
  'haru.toggle-git-panel': 'toggleGit',
  'haru.open-settings': 'settings',
  'haru.change-theme': 'themePicker',
  'haru.new-session': 'newSessionTab',
  'haru.focus-input': 'commandDeck',
  'haru.find-in-files': 'search',
  'haru.reload-window': 'reload',
  'haru.next-editor-tab': 'nextTab',
  'haru.previous-editor-tab': 'prevTab',
  'haru.close-editor-tab': 'closeTab',
};

/** Attach the default chord and its persisted key to a seed command. */
function enrichCommand(command: HaruCommand): HaruCommand {
  const shortcutKey = COMMAND_SHORTCUT_KEYS[command.id];
  if (!shortcutKey) return command;
  return { ...command, shortcutKey, shortcut: DEFAULT_SHORTCUTS[shortcutKey] };
}

let seeded = false;

export function ensureCommandsSeeded(): void {
  if (seeded) return;
  seeded = true;
  registerCommands(HARU_COMMANDS.map(enrichCommand));
}
