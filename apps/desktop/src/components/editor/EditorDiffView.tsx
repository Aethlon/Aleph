/**
 * A real Monaco diff editor for the file on screen.
 *
 * ## Why this is a MODE and not a second editor
 *
 * The one-editor rule in `SlidePanelViewer` is not a style preference. monaco
 * measures glyph advances and line height exactly once, when an editor is
 * created, and caches that `fontInfo` as the source of every view line's
 * vertical offset; an editor created inside a 0x0 host inherits degenerate
 * metrics that `layout()` cannot repair. So a second always-mounted editor
 * hidden with `display: none` is not "one extra editor", it is a second editor
 * guaranteed to be born broken.
 *
 * So the diff REPLACES the file editor in the same host box: `MonacoEditor`
 * renders either `<Editor>` or this, never both. Leaving the diff re-mounts the
 * file editor, which is safe because of two things this component relies on:
 *
 *  - the file `<Editor>` is mounted with `keepCurrentModel`, so
 *    @monaco-editor/react saves the outgoing editor's view state into its
 *    module-level cache instead of disposing the attached model. The unsaved
 *    buffer therefore survives the round trip, which is the same invariant the
 *    model swap is pinned on;
 *  - the surface re-registers the fresh editor instance with
 *    `agentDecorations` on mount, so a lock released while the diff was open
 *    is applied to the new instance rather than to the disposed one.
 *
 * The models this creates live under a `haru-diff:` scheme, NOT under the
 * file's own `file://` URI. That is load-bearing, not cosmetic: monaco's model
 * registry is keyed by URI and shared with the file editor, so a diff model on
 * `file://…` would either alias the live buffer (a read-only viewer silently
 * mutating the file) or be disposed out from under it on close.
 *
 * ## Theming
 *
 * There is no diff theme here, and there is no diff colour anywhere in this
 * file. `activeHaruThemeName()` is the theme `monacoSetup.applyHaruTheme`
 * already defines, and that theme already sets `diffEditor.insertedText*`,
 * `diffEditor.removedText*`, `diffEditorGutter.*LineBackground` and
 * `diffEditorOverview.*` from `--accent` / `--info` over `--bg-base`. Reusing
 * the name is the whole integration: 16 themes follow for free and there is no
 * second palette to keep in step.
 */
import { memo, useCallback, useEffect, useMemo, useRef, type CSSProperties } from 'react';
import { DiffEditor, type DiffOnMount } from '@monaco-editor/react';
import { PhosphorIcon } from '../PhosphorIcon';
import { useShallow } from 'zustand/react/shallow';
import {
  GitDiffIcon as GitCompareIcon,
  ColumnsIcon as LayoutTwoColumnIcon,
  RowsIcon as LayoutTwoRowIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import {
  monaco,
  activeHaruThemeName,
  applyHaruTheme,
  buildEditorOptions,
  languageIdFor,
} from '../../lib/editor/monacoSetup';
import { useEditorSettings, selectEditorSettingsSnapshot } from '../../lib/editor/editorSettings';
import { diffBeforeAfter } from '../../packages/markdown/diff';
import { Loader, usePrefersReducedMotion } from '../../packages/motion';
import './editor-changes.css';

/** Model identity for one side of the diff. Namespaced off `file://` so the
 *  diff's snapshots can never collide with - or be disposed out from under —
 *  the live buffer's model. */
export function diffModelUri(side: 'head' | 'work', path: string): string {
  return `haru-diff://${side}/${encodeURIComponent(path.replace(/\\/g, '/'))}`;
}

/**
 * Liveness for a diff editor, on the same terms as the file surface's
 * `isEditorAlive`: after disposal monaco nulls the editors' models, and
 * `model.isDisposed()` alone is falsy for a model that is gone, so the model
 * check IS the check. A ResizeObserver outlives the pane that owns it, and
 * laying out a dead diff editor is monaco's "Cannot read properties of
 * undefined (reading 'handleResize')".
 */
function isDiffAlive(editor: monaco.editor.IStandaloneDiffEditor | null): boolean {
  if (!editor) return false;
  try {
    const sides = [editor.getOriginalEditor?.(), editor.getModifiedEditor?.()];
    return sides.every((side) => {
      const model = side?.getModel?.();
      return !!model && !model.isDisposed();
    });
  } catch {
    return false;
  }
}

export interface EditorDiffViewProps {
  /** The file the diff is about. */
  path: string;
  fileName: string;
  /** Recovered HEAD text. */
  originalText: string;
  /** The buffer as it stood when the diff was opened. */
  modifiedText: string;
  added: number;
  removed: number;
  /**
   * Set when `modified` is the file on DISK rather than the buffer - the diff
   * could not be built against unsaved text, and saying so is the difference
   * between a useful answer and a wrong one.
   */
  modifiedNote: string | null;
  sideBySide: boolean;
  onSideBySideChange: (sideBySide: boolean) => void;
  onRefresh: () => void;
  refreshing?: boolean;
}

function EditorDiffView({
  path,
  fileName,
  originalText,
  modifiedText,
  added,
  removed,
  modifiedNote,
  sideBySide,
  onSideBySideChange,
  onRefresh,
  refreshing = false,
}: EditorDiffViewProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const editorRef = useRef<monaco.editor.IStandaloneDiffEditor | null>(null);
  const roRef = useRef<ResizeObserver | null>(null);
  const revealRafRef = useRef<number[] | null>(null);
  const reducedMotion = usePrefersReducedMotion();

  const language = useMemo(() => languageIdFor(fileName), [fileName]);
  const originalUri = useMemo(() => diffModelUri('head', path), [path]);
  const modifiedUri = useMemo(() => diffModelUri('work', path), [path]);
  // The header speaks the shared model's language: the same parser that feeds
  // the chat and review renderers counts the lines of the two documents Monaco
  // is showing. Monaco owns the intra-line word/char segments itself - it does
  // not expose them for replacement - so only the totals and the theme colours
  // can be aligned here.
  const sharedDiff = useMemo(
    () => diffBeforeAfter(originalText, modifiedText),
    [originalText, modifiedText],
  );
  const shownAdded = originalText || modifiedText ? sharedDiff.added : added;
  const shownRemoved = originalText || modifiedText ? sharedDiff.removed : removed;

  const settings = useEditorSettings(useShallow(selectEditorSettingsSnapshot));

  // One options object, so a settings change OR the split/unified toggle
  // reaches the live diff editor as a new identity - which is what makes
  // @monaco-editor/react call updateOptions() on it.
  const options = useMemo<monaco.editor.IStandaloneDiffEditorConstructionOptions>(() => ({
    ...buildEditorOptions({
      settings,
      // A diff is a viewer. `originalEditable: false` is the default, and the
      // modified side is pinned read-only so nothing here can reach the buffer.
      readOnly: true,
      reducedMotion,
      glyphMargin: false,
    }),
    originalEditable: false,
    renderSideBySide: sideBySide,
    // 0 = never collapse to unified on a narrow pane. A diff that silently
    // re-flows into one column under a drag is unreadable, and the toggle in
    // the header is the only thing that should change the layout.
    renderSideBySideInlineBreakpoint: 0,
    renderOverviewRuler: true,
    diffAlgorithm: 'advanced',
    ignoreTrimWhitespace: false,
    // The minimap and sticky scroll of the file editor are per-model affordances
    // that read as noise on two columns, and sticky is actively wrong here.
    minimap: { enabled: false },
    stickyScroll: { enabled: false },
    scrollBeyondLastLine: true,
    hideUnchangedRegions: { enabled: false },
  }), [settings, reducedMotion, sideBySide]);

  // Dev-only probe, the same gate the file surface uses. A diff editor is a
  // second monaco view model and therefore a second chance to be measured at
  // 0x0, so it gets the same instrumentation - and the same gate, so a
  // packaged build folds it away to a boolean.
  const metricsDiag = import.meta.env.DEV && import.meta.env.MODE !== 'test';

  const reportMetrics = useCallback((phase: string) => {
    if (!metricsDiag) return;
    const ed = editorRef.current;
    if (!ed || !isDiffAlive(ed)) return;
    try {
      const original = ed.getOriginalEditor();
      const modified = ed.getModifiedEditor();
      console.log(
        '[haru:diff-metrics]',
        JSON.stringify({
          phase,
          path,
          original: original.getLayoutInfo(),
          modified: modified.getLayoutInfo(),
          originalLines: original.getModel()?.getLineCount() ?? 0,
          modifiedLines: modified.getModel()?.getLineCount() ?? 0,
        }),
      );
    } catch (e) {
      console.log('[haru:diff-metrics] probe failed', e);
    }
  }, [metricsDiag, path]);

  const handleMount: DiffOnMount = (editor) => {
    editorRef.current = editor;
    try {
      applyHaruTheme();
    } catch {
      monaco.editor.setTheme(activeHaruThemeName());
    }

    const layoutToHost = () => {
      const host = hostRef.current;
      if (!host || !isDiffAlive(editor)) return;
      if (host.clientWidth > 0 && host.clientHeight > 0) editor.layout();
    };

    // A 0 -> non-zero jump means this diff was mounted into a host that had no
    // box. Layout alone re-reads the box and leaves monaco's cached fontInfo
    // exactly as the 0x0 mount left it, so the reveal has to re-measure too —
    // deferred a double frame, because the observer can land before the flip has
    // committed to the WebView's layout tree.
    const recoverFromReveal = () => {
      if (!isDiffAlive(editor)) return;
      reportMetrics('reveal:before');
      const first = requestAnimationFrame(() => {
        const second = requestAnimationFrame(() => {
          revealRafRef.current = null;
          if (!isDiffAlive(editor)) return;
          layoutToHost();
          monaco.editor.remeasureFonts?.();
          reportMetrics('reveal:after');
        });
        revealRafRef.current = [second];
      });
      revealRafRef.current = [first];
    };

    const observeTarget = hostRef.current;
    if (observeTarget) {
      let lastW = 0;
      let lastH = 0;
      const ro = new ResizeObserver((entries) => {
        const rect = entries[0]?.contentRect;
        const w = rect?.width ?? 0;
        const h = rect?.height ?? 0;
        const revealed = (lastW === 0 || lastH === 0) && w > 0 && h > 0;
        lastW = w;
        lastH = h;
        // isDiffAlive first: this callback keeps firing after the pane that owns
        // the diff is gone, and a dead diff editor must not be laid out.
        if (!isDiffAlive(editor)) return;
        queueMicrotask(() => {
          if (revealed) recoverFromReveal();
          else layoutToHost();
        });
      });
      ro.observe(observeTarget);
      roRef.current = ro;
    }

    // The same late-font repair the file surface does: a face that applies
    // after monaco measured skews the cached metrics, and this editor may well
    // have been created after the file editor and before the face landed.
    void document.fonts?.ready.then(
      () => {
        if (!isDiffAlive(editor)) return;
        monaco.editor.remeasureFonts?.();
        layoutToHost();
        reportMetrics('fonts:ready');
      },
      () => {
        /* ready never rejects in practice; a failure here must not surface */
      },
    );

    requestAnimationFrame(() => {
      requestAnimationFrame(layoutToHost);
    });
  };

  useEffect(() => {
    return () => {
      roRef.current?.disconnect();
      roRef.current = null;
      if (revealRafRef.current) {
        for (const id of revealRafRef.current) cancelAnimationFrame(id);
        revealRafRef.current = null;
      }
      editorRef.current = null;
    };
  }, []);

  const headerStyle: CSSProperties = {
    display: 'flex',
    alignItems: 'center',
    gap: 8,
    padding: '5px 12px',
    borderBottom: '1px solid var(--border-subtle)',
    background: 'var(--bg-surface)',
    flexShrink: 0,
    overflowX: 'auto',
    scrollbarWidth: 'none',
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div style={headerStyle}>
        <span
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            flexShrink: 0,
            color: 'var(--text-muted)',
            fontSize: 'var(--font-2xs)',
            fontFamily: 'var(--font-mono)',
          }}
        >
          <PhosphorIcon icon={GitCompareIcon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
          <span style={{ color: 'var(--text-faint)' }}>HEAD</span>
          <span style={{ color: 'var(--text-faint)' }}>vs</span>
          <span style={{ color: 'var(--text-main)' }} title={path}>{fileName}</span>
          {modifiedNote && (
            <span style={{ color: 'var(--warning)' }} title="The buffer has edits the last commit has never seen, so the right-hand side is the file on disk.">
              {modifiedNote}
            </span>
          )}
        </span>
        <span
          style={{ display: 'inline-flex', gap: 6, flexShrink: 0, fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)' }}
          title="Lines added and removed between HEAD and this buffer, counted by the shared diff model"
        >
          <span style={{ color: 'var(--success)' }}>+{shownAdded}</span>
          <span style={{ color: 'var(--error)' }}>-{shownRemoved}</span>
        </span>
        <div style={{ flex: 1, minWidth: 8 }} />
        {/* The layout toggle. Two states, both explicit, both announced - the
            point of the component is that the layout is a choice rather than
            something the width decides. */}
        <div
          role="group"
          aria-label="Diff layout"
          style={{ display: 'inline-flex', gap: 1, flexShrink: 0, background: 'var(--overlay-hover)', borderRadius: 'var(--radius-sm)', padding: 1 }}
        >
          <button
            type="button"
            className="editor-action-btn"
            aria-pressed={sideBySide}
            aria-label="Side by side"
            title="Side by side"
            onClick={() => onSideBySideChange(true)}
            style={{ color: sideBySide ? 'var(--accent)' : 'var(--text-faint)' }}
          >
            <PhosphorIcon icon={LayoutTwoColumnIcon} size={13} strokeWidth={1.5} color="currentColor" />
          </button>
          <button
            type="button"
            className="editor-action-btn"
            aria-pressed={!sideBySide}
            aria-label="Unified"
            title="Unified (one column)"
            onClick={() => onSideBySideChange(false)}
            style={{ color: sideBySide ? 'var(--text-faint)' : 'var(--accent)' }}
          >
            <PhosphorIcon icon={LayoutTwoRowIcon} size={13} strokeWidth={1.5} color="currentColor" />
          </button>
        </div>
        <button
          type="button"
          className="editor-action-btn"
          onClick={onRefresh}
          disabled={refreshing}
          title="Reload the diff from git"
          aria-label="Reload the diff from git"
        >
          {refreshing
            ? <Loader size={3} gap={2} />
            : <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.5} color="currentColor" />}
        </button>
        {/* No close button here on purpose. This component only ever renders
            inside the surface's own toolbar row, which already carries the
            open/close control and the Escape binding; a second one 36px above it
            would be two controls for one state, and two controls for one state
            is how only one of them ends up wired. */}
      </div>
      <div
        ref={hostRef}
        data-testid="haru-diff-host"
        aria-label={`Diff for ${fileName}: +${shownAdded} −${shownRemoved}`}
        style={{ flex: 1, minHeight: 0, minWidth: 0, width: '100%', position: 'relative' }}
      >
        <DiffEditor
          theme={activeHaruThemeName()}
          // Registry keys, namespaced off `file://` (see diffModelUri).
          originalModelPath={originalUri}
          modifiedModelPath={modifiedUri}
          original={originalText}
          modified={modifiedText}
          language={language}
          originalLanguage={language}
          modifiedLanguage={language}
          width="100%"
          height="100%"
          // Both models belong to the diff alone, so the close must not dispose
          // them: monaco's registry is keyed by URI and a disposed key would
          // make the next open of the same file re-seed a model the file editor
          // may still be holding.
          keepCurrentOriginalModel
          keepCurrentModifiedModel
          onMount={handleMount}
          options={options}
        />
      </div>
    </div>
  );
}

export default memo(EditorDiffView);
