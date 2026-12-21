// SlidePanelViewer — the workbench tab host: file tabs (Monaco), image/binary
// viewers, and generic view tabs across 1..4 resizable panes.
//
// A `view:<id>` tab is a panel, not a file, and it is rendered here through one
// path: `viewTabs/ViewTabHost` looks the id up in `viewTabs/registry.ts` and
// mounts whatever is registered. Adding a full-centre view used to mean adding
// an `if` to `AppShell` (there were two) and an absolute overlay with a
// hard-coded tab-strip height to keep the tabs clickable; it now means a
// `registerViewTab` call. The shell has no knowledge of any view.
//
// It owns NO status surface. What the footer shows about the editor (path,
// language, server state, caret, mode hints) is derived once in
// `hooks/useEditorStatus` and rendered by `BottomStatus`; this file reads the
// same selector for the two facts it genuinely needs — the pane layout and the
// pane's `onCursorChange` — so the two surfaces cannot disagree. A `view:` tab
// contributes nothing to that footer: it has no file, so there is no path, no
// language and no server state to name.
import { Fragment, memo, useCallback, useEffect, useState, type DragEvent, type ReactNode } from 'react';
import { convertFileSrc, invoke } from '../lib/transport';
import { PhosphorIcon } from './PhosphorIcon';
import { AnimatePresence } from 'framer-motion';
import {
  XIcon as Cancel01Icon,
  FileCodeIcon,
  ImageIcon as Image01Icon,
  FileIcon as File01Icon,
  WarningCircleIcon as AlertCircleIcon,
  LinkIcon as Link01Icon,
  PlusIcon as Add01Icon,
  MinusIcon as MinusSignIcon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  SplitHorizontalIcon as SplitIcon,
} from '@phosphor-icons/react';
import { useStore } from '../store';
import { getActiveSurface } from '../lib/surface';
import { useHaruStore } from '../store/haruStore';
import { editorPathLabel, languageFor, useEditorStatus, type EditorTab } from '../hooks/useEditorStatus';
import { sandboxRoot } from '../lib/api/files';
import MonacoEditor, { disposeMonacoForPath } from './editor/MonacoEditor';
import EditorErrorBoundary from './editor/EditorErrorBoundary';
import { UnsavedFileConfirm } from './UnsavedWorkDialog';
import { ResizablePanelGroup, ResizablePanel, ResizableHandle } from './ui/resizable';
import { MAX_EDITOR_PANES, closePane as closePaneAction, splitEditorRight } from '../store/terminalStore';
// The host that turns a `view:<id>` tab into pixels. It reads the registry and
// knows NONE of the panels: which ids exist is registered by the shell
// (`layouts/AppShell.tsx` -> `viewTabs/builtinViews`), so this file - and every
// test that mounts it - does not pull in the agents console or the memory view
// tree to render a file tab.
import ViewTabHost from './viewTabs/ViewTabHost';
import { isViewTabPath } from './viewTabs/registry';

function HexDump({ bytes }: { bytes: Uint8Array }) {
  const out: { offset: string; hex: string; ascii: string }[] = [];
  for (let i = 0; i < bytes.length; i += 16) {
    const slice = bytes.subarray(i, Math.min(i + 16, bytes.length));
    const hex = Array.from(slice).map(b => b.toString(16).padStart(2, '0')).join(' ').padEnd(48, ' ');
    const ascii = Array.from(slice).map(b => (b >= 0x20 && b <= 0x7e) ? String.fromCharCode(b) : '.').join('');
    out.push({ offset: i.toString(16).padStart(8, '0'), hex, ascii });
  }
  return (
    <pre style={{ fontFamily: 'var(--font-mono)', fontSize: 'var(--font-xs)', lineHeight: 1.6, color: 'var(--text-main)', margin: 0, padding: 20, whiteSpace: 'pre', background: 'var(--bg-deep)' }}>
      {out.map(l => (
        <div key={l.offset}>
          <span style={{ color: 'var(--info)' }}>{l.offset}</span>{'  '}
          <span style={{ color: 'var(--text-muted)' }}>{l.hex}</span>{'  '}
          <span style={{ color: 'var(--success)' }}>{l.ascii}</span>
        </div>
      ))}
    </pre>
  );
}

function ImageTab({ path, name }: { path: string; name: string }) {
  const [zoom, setZoom] = useState(1);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0, background: 'var(--bg-surface)' }}>
        <PhosphorIcon icon={Image01Icon} size={13} strokeWidth={1.5} color="var(--text-muted)" />
        <span style={{ fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)', flex: 1 }}>{path}</span>
        <button className="editor-action-btn" onClick={() => setZoom(z => Math.max(0.25, z - 0.25))} title="Zoom out"><PhosphorIcon icon={MinusSignIcon} size={13} strokeWidth={1.5} color="currentColor" /></button>
        <button className="editor-action-btn" onClick={() => setZoom(1)} title="Reset zoom"><span style={{ fontSize: 'var(--font-3xs)' }}>{Math.round(zoom * 100)}%</span></button>
        <button className="editor-action-btn" onClick={() => setZoom(z => Math.min(8, z + 0.25))} title="Zoom in"><PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.5} color="currentColor" /></button>
        <button className="editor-action-btn" onClick={() => invoke('plugin:opener|open_path', { path }).catch(() => {})} title="Open externally"><PhosphorIcon icon={Link01Icon} size={13} strokeWidth={1.5} color="currentColor" /></button>
      </div>
      <div style={{ flex: 1, overflow: 'auto', display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'repeating-conic-gradient(var(--overlay-hover) 0% 25%, transparent 0% 50%) 50% / 20px 20px', padding: 24 }}>
        <img
          src={convertFileSrc(path)}
          alt={name}
          style={{ transform: `scale(${zoom})`, transformOrigin: 'center', transition: 'transform 0.18s ease', maxWidth: zoom <= 1 ? '100%' : 'none', maxHeight: zoom <= 1 ? '100%' : 'none', imageRendering: zoom > 1.5 ? 'pixelated' : 'auto', borderRadius: 4, boxShadow: 'var(--elevation-modal)' }}
        />
      </div>
    </div>
  );
}

function FallbackTab({ path, kind }: { path: string; kind: string }) {
  const [hexBytes, setHexBytes] = useState<Uint8Array | null>(null);
  useEffect(() => {
    if (kind !== 'binary') return;
    invoke<number[]>('viewer_read_chunk', { path, offset: 0, len: 8192, sandboxRoot: sandboxRoot() }).then(b => setHexBytes(new Uint8Array(b))).catch(() => {});
  }, [path, kind]);
  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0, background: 'var(--bg-surface)' }}>
        <PhosphorIcon icon={File01Icon} size={13} strokeWidth={1.5} color="var(--text-muted)" />
        <span style={{ fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)', flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{path}</span>
        <button className="editor-action-btn" onClick={() => invoke('plugin:opener|open_path', { path }).catch(() => {})}><PhosphorIcon icon={Link01Icon} size={13} strokeWidth={1.5} color="currentColor" /><span>Open</span></button>
      </div>
      <div style={{ flex: 1, overflow: 'auto' }}>
        {kind === 'binary' && hexBytes ? <HexDump bytes={hexBytes} /> : (
          <div style={{ padding: 40, textAlign: 'center', color: 'var(--text-dim)', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 12 }}>
            <PhosphorIcon icon={AlertCircleIcon} size={44} strokeWidth={1.2} color="var(--warning)" />
            <div style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)' }}>
              {kind === 'pdf' ? 'PDF preview coming soon' : kind === 'too_large' ? 'File too large to preview' : 'Binary file'}
            </div>
            <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', maxWidth: 280 }}>Use "Open" to view it in your OS default app.</div>
          </div>
        )}
      </div>
    </div>
  );
}

// Last non-empty text handed to an editor, per path. The keep-mounted invariant
// means an editor's model is created exactly once, from whatever `content` the
// store had at that moment; if the store's copy is briefly missing (a legacy
// persisted tab, a restore that has not landed yet, a re-open mid-flight) the
// model would be created empty and — because @monaco-editor/react only ever
// seeds a model once — stay empty until the file is re-opened. Remembering the
// last known text makes the prop monotonic: a tab that has had content can never
// be handed '' again.
const lastKnownTabContent = new Map<string, string>();

/** Test-only escape hatch: clears the per-path content memo. */
export function _resetLastKnownTabContent(): void {
  lastKnownTabContent.clear();
}

function tabContentFor(tab: EditorTab): string {
  const content = tab.content;
  if (typeof content === 'string' && content.length > 0) {
    lastKnownTabContent.set(tab.path, content);
    return content;
  }
  return lastKnownTabContent.get(tab.path) ?? content ?? '';
}

/** Payload carried by HTML5 drag of a tab between panes. */
type TabDragPayload = { path: string; fromPane: string };

const TAB_MIME = 'haru/tab';

// -- Per-pane action buttons (shared styling with the legacy chrome) --------

function paneActionButton(title: string, onClick: () => void, icon: ReactNode, dim = false) {
  return (
    <button
      onClick={onClick}
      title={title}
      disabled={dim}
      style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', width: 24, height: 24, borderRadius: 6, background: 'transparent', border: 'none', color: dim ? 'var(--text-dim)' : 'var(--text-dim)', opacity: dim ? 0.35 : 1, cursor: dim ? 'default' : 'pointer', transition: 'background 0.1s, color 0.1s' }}
      onMouseEnter={e => { if (!dim) { e.currentTarget.style.color = 'var(--text-main)'; e.currentTarget.style.background = 'var(--overlay-hover)'; } }}
      onMouseLeave={e => { e.currentTarget.style.color = 'var(--text-dim)'; e.currentTarget.style.background = 'transparent'; }}
    >
      {icon}
    </button>
  );
}

function TabBar({ tabs, activePath, onSelect, onClose, dirtyPaths, trailing, paneId, rootPath, dragTarget, onDragOverIndex, onDropAt }: {
  tabs: EditorTab[];
  activePath: string | null;
  onSelect: (p: string) => void;
  onClose: (p: string) => void;
  dirtyPaths: string[];
  trailing: ReactNode;
  paneId: string;
  /** Project root, so a tab label can be project-relative instead of absolute. */
  rootPath?: string;
  dragTarget: { paneId: string; index: number } | null;
  onDragOverIndex: (paneId: string, index: number) => void;
  onDropAt: (e: DragEvent<HTMLDivElement>, paneId: string) => void;
}) {
  const showInsertAt = (i: number) => dragTarget?.paneId === paneId && dragTarget.index === i;
  const renderTab = (tab: EditorTab, i: number) => {
    const isActive = tab.path === activePath;
    const lang = tab.kind === 'text' ? languageFor(tab.name) : null;
    const isDirty = dirtyPaths.includes(tab.path);
    return (
      <Fragment key={tab.path}>
        {showInsertAt(i) && <div style={{ width: 2, alignSelf: 'stretch', margin: '3px 0', borderRadius: 1, background: 'var(--accent)', flexShrink: 0 }} />}
        <div
          draggable
          onDragStart={(e) => {
            const payload: TabDragPayload = { path: tab.path, fromPane: paneId };
            e.dataTransfer.setData(TAB_MIME, JSON.stringify(payload));
            e.dataTransfer.effectAllowed = 'move';
          }}
          onDragOver={(e) => {
            e.preventDefault();
            e.stopPropagation();
            e.dataTransfer.dropEffect = 'move';
            const r = e.currentTarget.getBoundingClientRect();
            const after = e.clientX > r.left + r.width / 2;
            onDragOverIndex(paneId, i + (after ? 1 : 0));
          }}
          onDrop={(e) => { e.preventDefault(); e.stopPropagation(); onDropAt(e, paneId); }}
          onClick={() => onSelect(tab.path)}
          onAuxClick={(e) => { if (e.button === 1) { e.preventDefault(); onClose(tab.path); } }}
          // The label is project-relative to save width; the tooltip is the
          // absolute path, so the full location is one hover away. It used to
          // show the language name instead, which the status strip already
          // spells out as a badge.
          title={tab.path}
          style={{
            display: 'flex', alignItems: 'center', gap: 6,
            padding: '0 10px', height: 30, cursor: 'pointer', flexShrink: 0,
            margin: '0 2px',
            borderRadius: 6,
            background: isActive ? 'var(--overlay-active)' : 'transparent',
            boxShadow: 'none',
            transition: 'background 0.12s ease, box-shadow 0.12s ease',
            position: 'relative',
          }}
          onMouseEnter={(e) => { if (!isActive) e.currentTarget.style.background = 'var(--overlay-hover)'; }}
          onMouseLeave={(e) => { if (!isActive) e.currentTarget.style.background = 'transparent'; }}
        >
          {tab.kind === 'text' && lang
            ? <span style={{ width: 8, height: 8, borderRadius: 2, background: lang.color, flexShrink: 0 }} />
            : tab.kind === 'view' ? <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.5} color="var(--accent)" style={{ flexShrink: 0 }} />
            : tab.kind === 'image' ? <PhosphorIcon icon={Image01Icon} size={11} strokeWidth={1.5} color="var(--text-muted)" style={{ flexShrink: 0 }} />
            : <PhosphorIcon icon={FileCodeIcon} size={11} strokeWidth={1.5} color="var(--text-muted)" style={{ flexShrink: 0 }} />}
          {isDirty && tab.kind === 'text' && <span style={{ width: 6, height: 6, borderRadius: 3, background: 'var(--accent)', flexShrink: 0 }} />}
          <span style={{ fontSize: 'var(--font-xs)', color: isActive ? 'var(--text-main)' : 'var(--text-muted)', whiteSpace: 'nowrap', maxWidth: 140, overflow: 'hidden', textOverflow: 'ellipsis' }}>
            {tab.kind === 'view' ? tab.name : editorPathLabel(tab.path, rootPath)}
          </span>
          <button
            onClick={e => {
              e.stopPropagation();
              onClose(tab.path);
            }}
            style={{ width: 15, height: 15, display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'transparent', border: 'none', borderRadius: 3, color: 'var(--text-dim)', cursor: 'pointer', padding: 0, marginLeft: 2, flexShrink: 0, opacity: isActive ? 0.6 : 0, transition: 'color 0.1s, background 0.1s, opacity 0.1s' }}
            onMouseEnter={e => { e.currentTarget.style.color = 'var(--text-main)'; e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.opacity = '1'; }}
            onMouseLeave={e => { e.currentTarget.style.color = 'var(--text-dim)'; e.currentTarget.style.background = 'transparent'; e.currentTarget.style.opacity = isActive ? '0.6' : '0'; }}
          >
            <PhosphorIcon icon={Cancel01Icon} size={10} strokeWidth={1.5} color="currentColor" />
          </button>
        </div>
      </Fragment>
    );
  };

  return (
    <div
      style={{ display: 'flex', alignItems: 'center', background: 'transparent', flexShrink: 0, height: 36 }}
      className="haru-editor-tabs"
      onDragOver={(e) => {
        // Strip-level hover (gaps / empty area) ? insert at end. Tab-level
        // handlers stopPropagation and take precedence.
        e.preventDefault();
        e.dataTransfer.dropEffect = 'move';
        onDragOverIndex(paneId, tabs.length);
      }}
      onDrop={(e) => { e.preventDefault(); e.stopPropagation(); onDropAt(e, paneId); }}
    >
      {tabs.map(renderTab)}
      {showInsertAt(tabs.length) && <div style={{ width: 2, alignSelf: 'stretch', margin: '3px 0', borderRadius: 1, background: 'var(--accent)', flexShrink: 0 }} />}
      {tabs.length === 0 && (
        dragTarget?.paneId === paneId ? (
          <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--accent)', padding: '0 12px', border: '1px dashed var(--accent)', borderRadius: 6, lineHeight: 2.2, margin: '0 4px' }}>Drop tab here</span>
        ) : (
          <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', padding: '0 12px' }}>Editor</span>
        )
      )}
      <div style={{ marginLeft: 'auto', display: 'flex', alignItems: 'center', padding: '0 8px', gap: 2 }}>
        {trailing}
      </div>
    </div>
  );
}

function SlidePanelViewer() {
  const slidePanelActiveTab  = useStore(s => s.slidePanelActiveTab);
  const focusedPaneId        = useStore(s => s.focusedPaneId);
  const closeSlidePanelTab   = useStore(s => s.closeSlidePanelTab);
  const setActiveInPane      = useStore(s => s.setActiveInPane);
  const moveTabBetweenPanes  = useStore(s => s.moveTabBetweenPanes);
  const setFocusedPane       = useStore(s => s.setFocusedPane);
  const dirtyFiles           = useStore(s => s.dirtyFiles);
  const projectPath          = useHaruStore((s) => s.currentProject?.path);

  // The pane layout, the visible tabs and the focused pane's active tab all
  // come from the shared editor-status selector: the footer derives the same
  // facts from it, and a second copy here is a second answer to "which file is
  // on screen".
  const { panes, visibleTabs, tabId: focusedActive, reportCursor } = useEditorStatus();

  const [pendingClosePath, setPendingClosePath] = useState<string | null>(null);

  // Drag-and-drop state: target tracked for insertion-index ghosting (the
  // dragged payload itself travels via dataTransfer).
  const [dragTarget, setDragTarget] = useState<{ paneId: string; index: number } | null>(null);

  const closeTab = useCallback((path: string) => {
    // A view tab has no buffer, so it closes straight away - there is nothing
    // to lose and no monaco model to dispose. Same path for the registry host's
    // close action, which is what Ctrl+W, the tab strip's × and a panel's own
    // restore control all call.
    if (isViewTabPath(path)) {
      closeSlidePanelTab(path);
      return;
    }
    if (useStore.getState().dirtyFiles.includes(path)) {
      setPendingClosePath(path);
      return;
    }
    disposeMonacoForPath(path);
    closeSlidePanelTab(path);
  }, [closeSlidePanelTab]);

  // Ctrl+W closes the active tab of the FOCUSED pane — the same tab the footer
  // names, since both read `tabId` from the shared editor-status selector.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'ide') return;
      if ((e.ctrlKey || e.metaKey) && e.key === 'w') {
        if (!focusedActive) return;
        e.preventDefault();
        closeTab(focusedActive);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [focusedActive, closeTab]);

  // Ctrl+Tab cycles the active tab WITHIN the focused pane; wrapping past the
  // edge advances pane focus round-robin (reverse with Shift).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (getActiveSurface() !== 'ide') return;
      if (!((e.ctrlKey || e.metaKey) && e.key === 'Tab')) return;
      const target = e.target as HTMLElement | null;
      if (target && target.closest('input, textarea, select, [contenteditable="true"]')) return;
      e.preventDefault();
      const st = useStore.getState();
      const list = st.slidePanes.length > 0 ? st.slidePanes : [{ id: 'main', tabs: [] as string[], active: null as string | null }];
      if (list.length === 0) return;
      const fpIdx = Math.max(0, list.findIndex(p => p.id === st.focusedPaneId));
      const fp = list[fpIdx];
      const dir = e.shiftKey ? -1 : 1;
      const cur = fp.active ? fp.tabs.indexOf(fp.active) : -1;
      const ni = cur + dir;
      if (ni >= 0 && ni < fp.tabs.length) {
        st.setActiveInPane(fp.id, fp.tabs[ni]);
        return;
      }
      // Wrap: advance focus round-robin...
      const npIdx = (fpIdx + dir + list.length) % list.length;
      const np = list[npIdx];
      if (np.id === fp.id) {
        // Single pane: wrap within itself instead.
        const wrapped = fp.tabs.length > 0 ? fp.tabs[(cur + dir + fp.tabs.length) % fp.tabs.length] : null;
        if (wrapped) st.setActiveInPane(fp.id, wrapped);
        return;
      }
      st.setFocusedPane(np.id);
      if (!np.active && np.tabs.length > 0) {
        st.setActiveInPane(np.id, dir === 1 ? np.tabs[0] : np.tabs[np.tabs.length - 1]);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const handleDropAt = useCallback((e: DragEvent<HTMLDivElement>, paneId: string) => {
    const idx = dragTarget?.paneId === paneId ? dragTarget.index : undefined;
    let payload: TabDragPayload | null = null;
    try {
      const raw = e.dataTransfer.getData(TAB_MIME);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed.path === 'string' && typeof parsed.fromPane === 'string') {
          payload = parsed;
        }
      }
    } catch { /* malformed payload — ignore */ }
    setDragTarget(null);
    if (!payload) return;
    if (payload.fromPane === paneId && idx === undefined) return;
    moveTabBetweenPanes(payload.path, paneId, idx);
    setFocusedPane(paneId);
  }, [dragTarget, moveTabBetweenPanes, setFocusedPane]);

  const handleDragOverIndex = useCallback((paneId: string, index: number) => {
    setDragTarget(prev => (prev?.paneId === paneId && prev.index === index ? prev : { paneId, index }));
  }, []);

  // The caret goes to the shared editor-status selector, which decides whether
  // this pane is the focused one; the footer is what renders it. Nothing here
  // keeps a copy.
  const mkCursorHandler = useCallback(
    (paneId: string, path: string) => (pos: { line: number; column: number } | null) => reportCursor(paneId, path, pos),
    [reportCursor],
  );

  const renderPaneBody = (pane: typeof panes[number]) => {
    const paneTabs = pane.tabs
      .map(p => visibleTabs.find(t => t.path === p))
      .filter((t): t is EditorTab => !!t);
    // `pane.active` can be null after a reconcile even though the pane still
    // holds tabs — every editor in it then gets `display: none` and the pane
    // renders blank until the user clicks a tab. Fall back to the store's
    // global active when it names a tab in THIS pane, then to the pane's last
    // tab, so an already-open tab is always the one on screen.
    const storedActive = slidePanelActiveTab;
    const candidateActive =
      pane.active && pane.tabs.includes(pane.active)
        ? pane.active
        : storedActive && pane.tabs.includes(storedActive)
          ? storedActive
          : (pane.tabs[pane.tabs.length - 1] ?? null);
    // `pane.tabs` only ever holds paths that survived the project's visibility
    // filter (the reconciler drops the rest), so the candidate is always found.
    const activeData = candidateActive ? visibleTabs.find(t => t.path === candidateActive) : undefined;
    // A view tab, decided the way `useEditorStatus` decides it: the namespace is
    // the truth, and `kind` is the fast path. A tab restored from an older
    // session can arrive with its `kind` missing, and a panel is not a file no
    // matter what the metadata says - treating it as one would hand `view:<id>`
    // to the binary viewer.
    const isView = !!activeData && (activeData.kind === 'view' || isViewTabPath(activeData.path));

    return (
      <div
        key={pane.id}
        onMouseDownCapture={() => setFocusedPane(pane.id)}
        style={{
          // Width contract: this node and every node below it take the pane's
          // cross size from the parent (align-self: stretch + min-width: 0),
          // never from a width of their own. A single level that sizes itself
          // is what strands the Monaco canvas (and its minimap) at a stale
          // measured width while the tab strip and status strip keep filling.
          display: 'flex', flexDirection: 'column', flex: '1 1 auto', alignSelf: 'stretch',
          height: '100%', width: '100%', minHeight: 0, minWidth: 0,
          outline: panes.length > 1 && pane.id === focusedPaneId ? '1px solid var(--border-strong)' : 'none',
          outlineOffset: -1,
        }}
      >
        <TabBar
          tabs={paneTabs}
          activePath={activeData?.path ?? null}
          dirtyPaths={dirtyFiles}
          paneId={pane.id}
          rootPath={projectPath}
          dragTarget={dragTarget}
          onDragOverIndex={handleDragOverIndex}
          onDropAt={handleDropAt}
          onSelect={(p) => setActiveInPane(pane.id, p)}
          onClose={closeTab}
          trailing={(
            <>
              {paneActionButton(
                'Split editor right',
                () => splitEditorRight(activeData?.path),
                <PhosphorIcon icon={SplitIcon} size={14} strokeWidth={1.5} color="currentColor" />,
                panes.length >= MAX_EDITOR_PANES,
              )}
              {panes.length > 1 && paneActionButton(
                'Close pane',
                () => closePaneAction(pane.id),
                <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.5} color="currentColor" />,
              )}
            </>
          )}
        />
        <div style={{ flex: 1, width: '100%', minWidth: 0, overflow: 'hidden', display: 'flex', flexDirection: 'column', minHeight: 0 }}>
          {/* ONE editor per pane, not one per tab. A hidden tab is a thing that
              does not exist: an editor created inside a `display: none` host is
              created at 0x0 and caches degenerate monaco font metrics that
              `layout()` cannot repair — that is the collapsed-view bug, and it
              survives every re-measure because the damage is in the view model,
              not the DOM. So the pane renders exactly one editor host and the
              active tab's `path` is what changes; the library swaps the model
              and preserves per-tab state via the editor-tab store. Note there
              is deliberately no `key` on the boundary or the editor: a key that
              changes with the path would unmount and re-create the editor, which
              is precisely the thing being avoided. */}
          {activeData && activeData.kind === 'text' ? (
            <div
              className="haru-editor-tab"
              style={{ flex: 1, minHeight: 0, minWidth: 0, width: '100%', display: 'flex' }}
            >
              <EditorErrorBoundary label={activeData.name}>
                <MonacoEditor
                  path={activeData.path}
                  name={activeData.name}
                  content={tabContentFor(activeData)}
                  paneId={pane.id}
                  onCursorChange={mkCursorHandler(pane.id, activeData.path)}
                />
              </EditorErrorBoundary>
            </div>
          ) : null}
          {isView && activeData ? (
            // A `view:` tab is a panel, and this is the ONE place a panel is
            // mounted: the registry (`viewTabs/registry.ts`) decides which one
            // from the tab's id, so a new view is a registration rather than
            // another branch here or in the shell. Mounted INSIDE the pane
            // body - the stage used to host panels as an absolute overlay
            // offset by a hard-coded tab-strip height, which put them outside
            // the pane that owns the tab and hid every pane resize from them.
            <ViewTabHost
              key={pane.id + activeData.path}
              path={activeData.path}
              name={activeData.name}
              onClose={() => closeTab(activeData.path)}
            />
          ) : null}
          {activeData && activeData.kind !== 'text' && !isView ? (
            activeData.kind === 'image' ? (
              <ImageTab key={pane.id + activeData.path} path={activeData.path} name={activeData.name} />
            ) : (
              <FallbackTab key={pane.id + activeData.path} path={activeData.path} kind={activeData.kind} />
            )
          ) : null}
          {!activeData && (
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', height: '100%', flexDirection: 'column', gap: 10 }}>
              <PhosphorIcon icon={FileCodeIcon} size={40} strokeWidth={1.2} color="var(--text-dim)" />
              <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)' }}>No file open</span>
              <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>Open a file from the explorer to edit it here</span>
            </div>
          )}
        </div>
      </div>
    );
  };

  // No status strip lives here any more: the footer (`components/agentic/
  // BottomStatus.tsx`) is the app's one status bar, and it renders the focused
  // pane's path, language, server state, caret and mode hints from
  // `useEditorStatus`. This file keeps the panes and nothing else.
  return (
    <div className="haru-editor-panel">
      {panes.length > 1 ? (
        <ResizablePanelGroup id="haru-editor-split" orientation="horizontal" style={{ flex: 1, minWidth: 0, minHeight: 0 }}>
          {panes.map((p, i) => (
            <Fragment key={p.id}>
              {i > 0 && <ResizableHandle id={`sep-editor-pane-${p.id}`} />}
              <ResizablePanel
                id={`editor-pane-${p.id}`}
                // Percentage strings, not numbers: react-resizable-panels
                // reads a bare number as pixels, which handed each split pane
                // a fixed px basis instead of a share of the stage.
                defaultSize={`${Math.round((100 / panes.length) * 100) / 100}%`}
                minSize="15%"
              >
                {renderPaneBody(p)}
              </ResizablePanel>
            </Fragment>
          ))}
        </ResizablePanelGroup>
      ) : panes.length === 1 ? (
        renderPaneBody(panes[0])
      ) : null}

      <AnimatePresence>
        {pendingClosePath && (
          <UnsavedFileConfirm
            key={pendingClosePath}
            path={pendingClosePath}
            onCancel={() => setPendingClosePath(null)}
          />
        )}
      </AnimatePresence>
    </div>
  );
}

export default memo(SlidePanelViewer);
