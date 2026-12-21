// Unified Command Palette + Quick Open.
//   plain query  -> workspace file search (fuzzy)
//   ">query"     -> command palette
//   "@query"     -> document symbols of the active editor tab (LSP)
//   ":12" / ":12,5" -> go to line/column
//
// Visual skeleton mirrors ThemePicker exactly (backdrop, tween, tokens).
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { invoke } from '@tauri-apps/api/core';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { getLspClient } from '../../lib/lsp/lspClient';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { fuzzyFilter, fuzzyScore } from '../../lib/fuzzy';
import { getAllCommands } from '../../lib/commands/registry';
import { formatChord, isCommandEnabled } from '../../packages/commands';
import { ensureCommandsSeeded } from '../../lib/commands/haruCommands';
import { syncExtensionCommands } from '../../lib/extensions/commands';
import { Loader } from '../../packages/motion';

type PaletteMode = 'files' | 'commands' | 'symbols' | 'goto';

interface SymbolRowInfo {
  name: string;
  kindLabel: string;
  line: number;
  column: number;
  depth: number;
}

interface PaletteRow {
  key: string;
  icon?: ReactNode;
  title: string;
  titlePositions?: number[];
  subtitle?: string;
  badge?: string;
  /** Stored chord (`ctrl+shift+p`); rendered through formatChord. */
  shortcut?: string;
  disabled?: boolean;
  run: () => void;
}

interface PaletteRecents {
  files: string[];
  commands: string[];
}

const RECENTS_KEY = 'haru-palette-recents';
const RECENTS_CAP = 8;

function loadRecents(): PaletteRecents {
  try {
    const raw = localStorage.getItem(RECENTS_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<PaletteRecents>;
      return {
        files: Array.isArray(parsed.files) ? parsed.files.slice(0, RECENTS_CAP) : [],
        commands: Array.isArray(parsed.commands) ? parsed.commands.slice(0, RECENTS_CAP) : [],
      };
    }
  } catch {
    /* malformed recents - start fresh */
  }
  return { files: [], commands: [] };
}

function pushRecent(kind: keyof PaletteRecents, value: string): void {
  try {
    const recents = loadRecents();
    const next = [value, ...recents[kind].filter((v) => v !== value)].slice(0, RECENTS_CAP);
    localStorage.setItem(RECENTS_KEY, JSON.stringify({ ...recents, [kind]: next }));
  } catch {
    /* storage unavailable */
  }
}

// -- Workspace file listing (cached module-level per project root) ----------

interface FindFilesPayload {
  files: string[];
}

let filesCacheRoot = '';
let filesCache: string[] | null = null;

async function loadWorkspaceFiles(projectRoot: string): Promise<string[]> {
  if (filesCache && filesCacheRoot === projectRoot) return filesCache;
  const res = await invoke<FindFilesPayload>('agent_find_files', {
    sandboxRoot: projectRoot,
    pattern: '*',
    maxResults: 2000,
  });
  filesCache = Array.isArray(res?.files) ? res.files : [];
  filesCacheRoot = projectRoot;
  return filesCache;
}

function invalidateFileCache(): void {
  filesCache = null;
  filesCacheRoot = '';
}

// -- Small local helpers (kept here so the palette never pulls monaco) ------

function extFromPath(path: string): string {
  const name = path.split(/[/\\]/).pop() ?? '';
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : '';
}

function pathToUri(path: string): string {
  if (path.startsWith('file://')) return path;
  const normalized = path.replace(/\\/g, '/');
  return normalized.startsWith('/') ? `file://${normalized}` : `file:///${normalized}`;
}

function basename(path: string): string {
  return path.split(/[/\\]/).pop() ?? path;
}

function displayDir(path: string, projectRoot: string): string {
  const norm = path.replace(/\\/g, '/');
  const root = projectRoot.replace(/\\/g, '/').replace(/\/$/, '');
  const rel = root && norm.toLowerCase().startsWith(root.toLowerCase())
    ? norm.slice(root.length).replace(/^\//, '')
    : norm;
  const dir = rel.split('/').slice(0, -1).join('/');
  return dir;
}

/**
 * True when `path` lives inside the open project. Quick-open is a project
 * surface, so recents and restored tabs from another workspace must not leak
 * into it - the sandbox is the boundary the user is working in.
 */
function isInsideProject(path: string, projectRoot: string): boolean {
  if (!projectRoot) return false;
  const norm = path.replace(/\\/g, '/').toLowerCase();
  const root = projectRoot.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
  return norm === root || norm.startsWith(root + '/');
}

const SYMBOL_KIND_LABELS: Record<number, string> = {
  1: 'File', 2: 'Module', 3: 'Namespace', 4: 'Package', 5: 'Class', 6: 'Method',
  7: 'Property', 8: 'Field', 9: 'Constructor', 10: 'Enum', 11: 'Interface',
  12: 'Function', 13: 'Variable', 14: 'Constant', 15: 'String', 16: 'Number',
  17: 'Boolean', 18: 'Array', 22: 'Enum member', 23: 'Struct', 24: 'Event',
  25: 'Operator', 26: 'Type parameter',
};

type RawSymbol = {
  name?: unknown;
  kind?: unknown;
  range?: { start?: { line?: unknown; character?: unknown } };
  selectionRange?: { start?: { line?: unknown; character?: unknown } };
  location?: { range?: { start?: { line?: unknown; character?: unknown } } };
  children?: unknown;
};

function collectSymbols(raw: unknown[], depth: number, out: SymbolRowInfo[]): void {
  for (const entry of raw) {
    if (!entry || typeof entry !== 'object') continue;
    const s = entry as RawSymbol;
    if (typeof s.name !== 'string' || !s.name) continue;
    const range = s.range ?? s.location?.range;
    const sel = s.selectionRange ?? range;
    const line = Number(sel?.start?.line ?? range?.start?.line ?? 0) + 1;
    const column = Number(sel?.start?.character ?? range?.start?.character ?? 0) + 1;
    out.push({
      name: s.name,
      kindLabel: SYMBOL_KIND_LABELS[Number(s.kind)] ?? 'Symbol',
      line,
      column,
      depth,
    });
    if (Array.isArray(s.children)) collectSymbols(s.children, depth + 1, out);
  }
}

// -- Fuzzy highlight rendering -----------------------------------------------

function HighlightedText({ text, positions }: { text: string; positions: number[] }) {
  if (!positions || positions.length === 0) return <>{text}</>;
  const matched = new Set(positions);
  const parts: ReactNode[] = [];
  let buf = '';
  let bufMatched = false;
  const flush = () => {
    if (!buf) return;
    parts.push(
      bufMatched ? (
        <b key={parts.length} style={{ color: 'var(--accent)', fontWeight: 700 }}>
          {buf}
        </b>
      ) : (
        <span key={parts.length}>{buf}</span>
      ),
    );
    buf = '';
  };
  for (let i = 0; i < text.length; i++) {
    const m = matched.has(i);
    if (m !== bufMatched) {
      flush();
      bufMatched = m;
    }
    buf += text[i];
  }
  flush();
  return <>{parts}</>;
}

// -- Component ---------------------------------------------------------------

const easeSnappy = { type: 'tween' as const, ease: [0.4, 0, 0.2, 1] as const, duration: 0.18 };

export default function CommandPalette() {
  ensureCommandsSeeded();

  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);
  const [workspaceFiles, setWorkspaceFiles] = useState<string[]>([]);
  const [loadingFiles, setLoadingFiles] = useState(false);
  const [symbols, setSymbols] = useState<SymbolRowInfo[]>([]);
  const [loadingSymbols, setLoadingSymbols] = useState(false);
  const [recents, setRecents] = useState<PaletteRecents>({ files: [], commands: [] });

  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const symbolsLoadedForRef = useRef<string>('');

  const projectRoot = useHaruStore((s) => s.currentProject?.path);
  const slidePanelTabs = useStore((s) => s.slidePanelTabs);
  const activeTabPath = useStore((s) => s.slidePanelActiveTab);
  const shortcuts = useStore((s) => s.shortcuts);

  const activeTextTab =
    activeTabPath &&
    !activeTabPath.startsWith('view:') &&
    !activeTabPath.startsWith('clip:') &&
    (slidePanelTabs.find((t) => t.path === activeTabPath)?.kind === 'text' ||
      /\.[A-Za-z0-9]+$/.test(activeTabPath))
      ? activeTabPath
      : null;

  const trimmed = query.replace(/^\s+/, '');
  const mode: PaletteMode = trimmed.startsWith('>')
    ? 'commands'
    : trimmed.startsWith('@')
      ? 'symbols'
      : trimmed.startsWith(':')
        ? 'goto'
        : 'files';

  // -- Open / close --
  const openPalette = useCallback((initialMode: Exclude<PaletteMode, 'goto'>) => {
    ensureCommandsSeeded();
    // Extension commands register into the same registry HARU's own use, so
    // every row below already reads them with no palette-side special case.
    // Fire-and-forget: the rows arrive a beat later rather than delaying the
    // open, and `syncExtensionCommands` never rejects.
    void syncExtensionCommands((message) => useStore.getState().addNotification(message, 'info'));
    setRecents(loadRecents());
    setQuery(
      initialMode === 'commands' ? '>' : initialMode === 'symbols' ? '@' : '',
    );
    setActiveIdx(0);
    setOpen(true);
  }, []);

  const closePalette = useCallback(() => {
    setOpen(false);
    symbolsLoadedForRef.current = '';
  }, []);

  // External triggers: haru:quick-open (files) / haru:command-palette (> cmds)
  useEffect(() => {
    const hQuick = () => openPalette('files');
    const hCmd = () => openPalette('commands');
    window.addEventListener('haru:quick-open', hQuick);
    window.addEventListener('haru:command-palette', hCmd);
    // Invalidate the cached workspace listing whenever indexing completes.
    const unsubIndexing = globalEventBus.on('indexing-done', () => invalidateFileCache());
    return () => {
      window.removeEventListener('haru:quick-open', hQuick);
      window.removeEventListener('haru:command-palette', hCmd);
      unsubIndexing();
    };
  }, [openPalette]);

  // Focus input on open
  useEffect(() => {
    if (open) requestAnimationFrame(() => inputRef.current?.focus());
  }, [open]);

  // Load workspace files while open
  useEffect(() => {
    if (!open || !projectRoot) return;
    let cancelled = false;
    setLoadingFiles(true);
    loadWorkspaceFiles(projectRoot)
      .then((files) => {
        if (!cancelled) setWorkspaceFiles(files);
      })
      .catch(() => {
        if (!cancelled) setWorkspaceFiles([]);
      })
      .finally(() => {
        if (!cancelled) setLoadingFiles(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, projectRoot]);

  // Load document symbols when entering @ mode
  useEffect(() => {
    if (!open || mode !== 'symbols') return;
    const path = activeTextTab;
    if (!path) {
      setSymbols([]);
      setLoadingSymbols(false);
      return;
    }
    if (symbolsLoadedForRef.current === path) return;
    symbolsLoadedForRef.current = path;
    let cancelled = false;
    setLoadingSymbols(true);
    (async () => {
      try {
        const raw = await getLspClient().getDocumentSymbolsTyped(
          extFromPath(path),
          pathToUri(path),
        );
        const out: SymbolRowInfo[] = [];
        collectSymbols(Array.isArray(raw) ? raw : [], 0, out);
        if (!cancelled) setSymbols(out);
      } catch {
        if (!cancelled) setSymbols([]);
      } finally {
        if (!cancelled) setLoadingSymbols(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [open, mode, activeTextTab]);

  const selectFile = useCallback(
    (path: string) => {
      pushRecent('files', path);
      void useStore.getState().openFile(path);
      closePalette();
    },
    [closePalette],
  );

  const runCommand = useCallback(
    (id: string) => {
      const cmd = getAllCommands().find((c) => c.id === id);
      pushRecent('commands', id);
      closePalette();
      if (cmd && isCommandEnabled(cmd)) void cmd.run();
    },
    [closePalette],
  );

  const gotoLine = useCallback(
    (line: number, column: number) => {
      if (activeTextTab) {
        window.dispatchEvent(
          new CustomEvent('haru:goto-line', {
            detail: { path: activeTextTab, line, column },
          }),
        );
      }
      closePalette();
    },
    [activeTextTab, closePalette],
  );

  // -- Row building --
  const rows = useMemo<PaletteRow[]>((): PaletteRow[] => {
    const q = query.trim();
    if (mode === 'files') {
      const root = projectRoot || '';
      // The backend listing is already scoped to the sandbox, but filter again:
      // the fallback (open tabs) and the recents list are not, and a stale
      // recent from another project was the reported leak.
      const scopedWorkspace = workspaceFiles.filter((p) => isInsideProject(p, root));
      const scopedTabs = slidePanelTabs
        .filter((t) => t.kind === 'text' && !t.path.startsWith('view:') && !t.path.startsWith('clip:'))
        .map((t) => t.path)
        .filter((p) => isInsideProject(p, root));
      const source = scopedWorkspace.length > 0 ? scopedWorkspace : scopedTabs;

      if (!q) {
        const out: PaletteRow[] = [];
        const seen = new Set<string>();
        for (const p of recents.files.filter((p) => isInsideProject(p, root)).slice(0, 5)) {
          if (seen.has(p)) continue;
          seen.add(p);
          out.push({
            key: p,
            title: basename(p),
            subtitle: displayDir(p, projectRoot || ''),
            badge: extFromPath(p),
            run: () => selectFile(p),
          });
        }
        for (const p of source) {
          if (out.length >= 60) break;
          if (seen.has(p)) continue;
          seen.add(p);
          out.push({
            key: p,
            title: basename(p),
            subtitle: displayDir(p, projectRoot || ''),
            badge: extFromPath(p),
            run: () => selectFile(p),
          });
        }
        return out;
      }

      return fuzzyFilter(q, source, (p) => p.replace(/\\/g, '/'))
        .slice(0, 100)
        .map(({ item }) => {
          const name = basename(item);
          const nameRes = fuzzyScore(q, name);
          return {
            key: item,
            title: name,
            titlePositions: nameRes?.positions ?? [],
            subtitle: displayDir(item, projectRoot || ''),
            badge: extFromPath(item),
            run: () => selectFile(item),
          };
        });
    }

    if (mode === 'commands') {
      const text = q.startsWith('>') ? q.slice(1).trim() : '';
      // A disabled command stays registered (and runnable by id) but cannot run
      // from here, so the palette does not offer it.
      const all = getAllCommands().filter((cmd) => !cmd.hidden && isCommandEnabled(cmd));

      interface Scored {
        cmd: (typeof all)[number];
        score: number;
        positions: number[];
      }

      const scored: Scored[] = [];
      for (const cmd of all) {
        if (!text) {
          scored.push({ cmd, score: 0, positions: [] });
          continue;
        }
        const titleRes = fuzzyScore(text, cmd.title);
        let best = titleRes ? { score: titleRes.score * 1, positions: titleRes.positions } : null;
        for (const kw of cmd.keywords ?? []) {
          const res = fuzzyScore(text, kw);
          if (res && (!best || res.score * 0.85 > best.score)) {
            best = { score: res.score * 0.85, positions: [] };
          }
        }
        const idRes = fuzzyScore(text, cmd.id);
        if (idRes && (!best || idRes.score * 0.7 > best.score)) {
          best = { score: idRes.score * 0.7, positions: [] };
        }
        if (best) scored.push({ cmd, score: best.score, positions: best.positions });
      }

      if (!text) {
        scored.sort((a, b) => {
          const ra = recents.commands.indexOf(a.cmd.id);
          const rb = recents.commands.indexOf(b.cmd.id);
          if (ra !== -1 && rb !== -1) return ra - rb;
          if (ra !== -1) return -1;
          if (rb !== -1) return 1;
          return 0;
        });
      } else {
        scored.sort((a, b) => b.score - a.score);
      }

      return scored.slice(0, 100).map(({ cmd, positions }) => ({
        key: cmd.id,
        icon: cmd.icon ? <cmd.icon size={14} color="var(--text-muted)" /> : undefined,
        title: cmd.title,
        titlePositions: positions,
        subtitle: cmd.subtitle,
        shortcut: cmd.shortcutKey
          ? shortcuts[cmd.shortcutKey as keyof typeof shortcuts] ?? cmd.shortcut
          : cmd.shortcut,
        run: () => runCommand(cmd.id),
      }));
    }

    if (mode === 'symbols') {
      if (!activeTextTab) {
        return [
          {
            key: 'no-editor',
            title: 'No active editor tab',
            disabled: true,
            run: () => {},
          },
        ];
      }
      const text = q.startsWith('@') ? q.slice(1).trim() : '';
      const filtered = text
        ? fuzzyFilter(text, symbols, (s) => s.name)
            .filter(({ item }) => item.line > 0)
            .map(({ item, positions }) => ({ item, positions }))
        : symbols.map((item) => ({ item, positions: [] as number[] }));
      return filtered.slice(0, 200).map(({ item, positions }) => ({
        key: `${item.name}:${item.line}:${item.column}`,
        title: item.name,
        titlePositions: positions,
        subtitle: `${item.kindLabel} · line ${item.line}`,
        badge: String(item.line),
        run: () => {
          window.dispatchEvent(
            new CustomEvent('haru:goto-line', {
              detail: { path: activeTextTab, line: item.line, column: item.column },
            }),
          );
          closePalette();
        },
      }));
    }

    // goto mode
    const gotoMatch = /^:\s*(\d+)(?:\s*[,;.]\s*(\d+))?$/.exec(q);
    if (!gotoMatch) {
      return [
        {
          key: 'goto-hint',
          title: 'Type a line number - e.g. :12 or :12,5',
          disabled: true,
          run: () => {},
        },
      ];
    }
    const line = parseInt(gotoMatch[1], 10);
    const column = gotoMatch[2] ? parseInt(gotoMatch[2], 10) : 1;
    if (!activeTextTab) {
      return [{ key: 'goto-noeditor', title: 'No active editor tab', disabled: true, run: () => {} }];
    }
    return [
      {
        key: `goto:${line}:${column}`,
        title: `Go to line ${line}${column > 1 ? `, column ${column}` : ''}`,
        subtitle: basename(activeTextTab),
        run: () => gotoLine(line, column),
      },
    ];
  }, [
    mode,
    query,
    workspaceFiles,
    slidePanelTabs,
    projectRoot,
    recents,
    symbols,
    activeTextTab,
    shortcuts,
    selectFile,
    runCommand,
    gotoLine,
    closePalette,
  ]);

  // Clamp active index when the result list shrinks
  useEffect(() => {
    setActiveIdx((i) => Math.min(i, Math.max(0, rows.length - 1)));
  }, [rows.length]);

  // Scroll active row into view
  useEffect(() => {
    if (!open) return;
    const list = listRef.current;
    const child = list?.children[activeIdx] as HTMLElement | undefined;
    child?.scrollIntoView({ block: 'nearest' });
  }, [activeIdx, rows.length, open]);

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        closePalette();
        return;
      }
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setActiveIdx((i) => Math.min(i + 1, Math.max(0, rows.length - 1)));
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setActiveIdx((i) => Math.max(i - 1, 0));
      } else if (e.key === 'Enter') {
        e.preventDefault();
        const row = rows[Math.min(activeIdx, rows.length - 1)];
        if (row && !row.disabled) row.run();
      }
    },
    [rows, activeIdx, closePalette],
  );

  const placeholder =
    mode === 'files'
      ? 'Search files…  ( > commands · @ symbols · : line )'
      : mode === 'commands'
        ? 'Run a command…'
        : mode === 'symbols'
          ? 'Go to symbol in active file…'
          : 'Go to line - e.g. :12 or :12,5';

  const busy = (mode === 'files' && loadingFiles && workspaceFiles.length === 0) ||
    (mode === 'symbols' && loadingSymbols && symbols.length === 0);

  if (!open) return null;

  return (
    <AnimatePresence>
      <motion.div
        key="palette-backdrop"
        initial={{ opacity: 0 }}
        animate={{ opacity: 1 }}
        exit={{ opacity: 0 }}
        transition={{ duration: 0.12 }}
        style={{
          position: 'fixed',
          inset: 0,
          zIndex: 10000,
          background: 'color-mix(in srgb, var(--bg-deep) 62%, transparent)',
          display: 'flex',
          alignItems: 'flex-start',
          justifyContent: 'center',
          paddingTop: '12vh',
        }}
        onClick={closePalette}
      >
        <motion.div
          key="palette-panel"
          role="dialog"
          aria-modal="true"
          aria-label="Find or run a command"
          initial={{ opacity: 0, y: 8, scale: 0.97 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={{ opacity: 0, y: 8, scale: 0.97 }}
          transition={easeSnappy}
          onClick={(e) => e.stopPropagation()}
          style={{
            width: 640,
            maxWidth: '92vw',
            maxHeight: 520,
            display: 'flex',
            flexDirection: 'column',
            borderRadius: 12,
            border: '1px solid var(--border)',
            background: 'var(--bg-card, var(--bg-surface))',
            boxShadow: 'var(--elevation-modal), 0 0 0 1px var(--border)',
            overflow: 'hidden',
          }}
          onKeyDown={handleKeyDown}
        >
          {/* Filter input */}
          <div
            style={{
              padding: '12px 14px',
              borderBottom: '1px solid var(--border)',
              display: 'flex',
              alignItems: 'center',
              gap: 8,
            }}
          >
            <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.75} color="var(--text-muted)" />
            <input
              ref={inputRef}
              value={query}
              role="combobox"
              aria-expanded="true"
              aria-controls="haru-cmd-listbox"
              aria-autocomplete="list"
              aria-activedescendant={
                rows[activeIdx] ? `haru-cmd-opt-${activeIdx}` : undefined
              }
              aria-label="Find or run a command"
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveIdx(0);
              }}
              placeholder={placeholder}
              spellCheck={false}
              style={{
                flex: 1,
                background: 'transparent',
                border: 'none',
                outline: 'none',
                color: 'var(--text-main)',
                fontSize: 'var(--font-sm)',
                fontFamily: 'var(--font-sans)',
              }}
            />
            {busy && <Loader variant="dots" size={3} gap={2} />}
            <span className="haru-kbd">esc</span>
          </div>

          {/* Results */}
          <div
            id="haru-cmd-listbox"
            ref={listRef}
            role="listbox"
            aria-label="Results"
            style={{
              flex: 1,
              overflowY: 'auto',
              padding: 6,
            }}
          >
            {rows.length === 0 && (
              <div
                style={{
                  padding: '24px 0',
                  textAlign: 'center',
                  color: 'var(--text-muted)',
                  fontSize: 'var(--font-xs)',
                  fontFamily: 'var(--font-sans)',
                }}
              >
                No matches
              </div>
            )}
            {rows.map((row, i) => {
              const isCurrent = i === activeIdx;
              return (
                <button
                  key={row.key}
                  id={`haru-cmd-opt-${i}`}
                  role="option"
                  aria-selected={isCurrent}
                  aria-disabled={row.disabled || undefined}
                  onClick={() => {
                    if (!row.disabled) row.run();
                  }}
                  onMouseEnter={() => setActiveIdx(i)}
                  style={{
                    width: '100%',
                    display: 'flex',
                    alignItems: 'center',
                    gap: 10,
                    padding: '7px 10px',
                    borderRadius: 8,
                    border: isCurrent ? '1px solid var(--accent)' : '1px solid transparent',
                    background: isCurrent ? 'var(--bg-active)' : 'transparent',
                    cursor: row.disabled ? 'default' : 'pointer',
                    transition: 'background 0.1s, border-color 0.1s',
                    textAlign: 'left',
                    opacity: row.disabled ? 0.55 : 1,
                  }}
                >
                  {/* Leading slot: command icon or file-type badge */}
                  {row.icon ?? (row.badge ? (
                    <span
                      style={{
                        minWidth: 26,
                        textAlign: 'center',
                        fontSize: 'var(--font-3xs)',
                        fontFamily: 'var(--font-mono)',
                        color: 'var(--text-dim)',
                        padding: '2px 0',
                        borderRadius: 4,
                        background: 'var(--bg-surface)',
                        border: '1px solid var(--border)',
                        textTransform: 'uppercase',
                        letterSpacing: '0.04em',
                        flexShrink: 0,
                      }}
                    >
                      {row.badge.slice(0, 4)}
                    </span>
                  ) : null)}
                  {/* Title + subtitle */}
                  <span style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 1 }}>
                    <span
                      style={{
                        fontSize: 'var(--font-xs)',
                        fontFamily: 'var(--font-sans)',
                        color: 'var(--text-main)',
                        overflow: 'hidden',
                        textOverflow: 'ellipsis',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      <HighlightedText text={row.title} positions={row.titlePositions ?? []} />
                    </span>
                    {row.subtitle && (
                      <span
                        style={{
                          fontSize: 'var(--font-3xs)',
                          fontFamily: 'var(--font-mono)',
                          color: 'var(--text-dim)',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                          direction: 'rtl',
                          textAlign: 'left',
                        }}
                      >
                        {row.subtitle}
                      </span>
                    )}
                  </span>
                  {row.icon && row.badge && (
                    <span
                      style={{
                        fontSize: 'var(--font-3xs)',
                        fontFamily: 'var(--font-mono)',
                        color: 'var(--text-dim)',
                        flexShrink: 0,
                      }}
                    >
                      {row.badge}
                    </span>
                  )}
                  {row.shortcut && (
                    <span
                      className="haru-kbd"
                      style={{ flexShrink: 0 }}
                      title={`Shortcut: ${formatChord(row.shortcut)}`}
                    >
                      {formatChord(row.shortcut)}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          {/* Footer hints */}
          <div
            style={{
              padding: '8px 14px',
              borderTop: '1px solid var(--border)',
              display: 'flex',
              gap: 12,
              fontSize: 'var(--font-3xs)',
              fontFamily: "'Inter', sans-serif",
              color: 'var(--text-dim)',
              alignItems: 'center',
            }}
          >
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">↑</span>
              <span className="haru-kbd">↓</span>
              navigate
            </span>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">enter</span>
              select
            </span>
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
              <span className="haru-kbd">esc</span>
              close
            </span>
            <span style={{ marginLeft: 'auto', display: 'flex', gap: 8 }}>
              <span style={{ color: mode === 'files' ? 'var(--accent)' : undefined }}>files</span>
              <span style={{ color: mode === 'commands' ? 'var(--accent)' : undefined }}>&gt; commands</span>
              <span style={{ color: mode === 'symbols' ? 'var(--accent)' : undefined }}>@ symbols</span>
              <span style={{ color: mode === 'goto' ? 'var(--accent)' : undefined }}>: line</span>
            </span>
          </div>
        </motion.div>
      </motion.div>
    </AnimatePresence>
  );
}
