// ViewTabHost - the one place a `view:<id>` tab turns into pixels.
//
// The workbench hands a pane its body in `SlidePanelViewer`; when the active
// tab is a view, the body is this host, and the host is nothing more than the
// registry lookup plus a container that is honest about its size. That last
// part is the reason a view tab is now mounted IN its pane rather than in an
// absolute overlay over the stage: a panel rendered in the pane inherits the
// pane's cross size and reacts to a split, a drag of the sidebar or a promote
// with no extra bookkeeping.
//
// Two things every registered view gets for free:
//
//   1. A measured box. The host runs a ResizeObserver on itself and hands the
//      live content-box size to the panel through `ViewTabContext`
//      (`width` / `height`). A panel that paints a canvas, a virtualised table
//      or a graph must re-fit on those numbers, because a window `resize`
//      listener never hears about a pane resize - and the same panel is now
//      rendered both in a ~420px side rail and across the whole centre stage.
//   2. A crash boundary and a close action, so one broken panel degrades to a
//      card with a Retry instead of blanking the workbench, and so `Ctrl+W`,
//      the tab strip's × and a panel's own restore control are the same
//      action.
//
// An id with nothing registered renders the unknown-view card: a tab whose
// panel has gone away is still a tab, and a blank pane tells the user nothing
// about whether the app or their click failed.
import { Component, memo, useEffect, useRef, useState, type ErrorInfo, type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  XIcon as Cancel01Icon,
  EyeSlashIcon as ViewOffIcon,
} from '@phosphor-icons/react';
import { getViewTab, viewTabId, type ViewPlacement, type ViewTabDefinition } from './registry';
import { FONTS } from '../agentic/constants';

interface ViewTabHostProps {
  /** The tab's path, `view:<id>`. */
  path: string;
  /** The tab's label from the store; only used when nothing is registered. */
  name?: string;
  /** Close the tab. Wired to the store's `closeSlidePanelTab` by the viewer. */
  onClose: () => void;
  /** Which host this is. The centre stage is the only host today; the rail
   *  mounts the same panels directly, so a panel can be rendered either way. */
  placement?: ViewPlacement;
}

interface HostSize {
  width: number;
  height: number;
}

/**
 * Per-view crash boundary. Kept local rather than imported from the shell: the
 * shell imports the viewer, so borrowing its boundary would close the cycle the
 * registry exists to break. The card is a sentence plus one action, per the
 * empty-state rule.
 */
class ViewErrorBoundary extends Component<{ name: string; children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // Surfaced through the console only: the crash-recovery ring is wired to
    // editor surfaces, and a panel crash is not an editor crash.
    console.error(`[haru] view tab "${this.props.name}" crashed`, error, info.componentStack);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <div style={{ flex: 1, minHeight: 0, display: 'flex', alignItems: 'center', justifyContent: 'center', padding: 20 }}>
        <div style={{ maxWidth: 380, width: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 8, textAlign: 'center' }}>
          <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.3} color="var(--error)" />
          <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)' }}>{this.props.name} could not be shown</span>
          <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--text-dim)', wordBreak: 'break-word' }}>
            {error.message.slice(0, 240)}
          </span>
          <button
            onClick={() => this.setState({ error: null })}
            style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-main)', background: 'var(--overlay-hover)', border: 'none', borderRadius: 6, padding: '4px 12px', cursor: 'pointer' }}
          >
            Try again
          </button>
        </div>
      </div>
    );
  }
}

/** Nothing is registered under this id. A sentence, the id, one action. */
function UnknownView({ id, onClose }: { id: string; onClose: () => void }) {
  return (
    <div
      role="status"
      data-testid="view-tab-unknown"
      style={{ flex: 1, minHeight: 0, display: 'flex', alignItems: 'center', justifyContent: 'center', padding: 20 }}
    >
      <div style={{ maxWidth: 380, width: '100%', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 8, textAlign: 'center' }}>
        <PhosphorIcon icon={ViewOffIcon} size={24} strokeWidth={1.2} color="var(--text-dim)" />
        <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)' }}>This view is not available</span>
        <span style={{ fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--text-dim)', wordBreak: 'break-all' }}>
          {id || 'view'}
        </span>
        <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
          The panel that owned this tab is not registered, so there is nothing to show here.
        </span>
        <button
          onClick={onClose}
          style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 'var(--font-2xs)', color: 'var(--text-main)', background: 'var(--overlay-hover)', border: 'none', borderRadius: 6, padding: '4px 12px', cursor: 'pointer' }}
        >
          <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} color="currentColor" />
          Close this tab
        </button>
      </div>
    </div>
  );
}

function ViewTabHost({ path, name, onClose, placement = 'center' }: ViewTabHostProps) {
  const definition: ViewTabDefinition | undefined = getViewTab(path);
  const id = viewTabId(path);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<HostSize>({ width: 0, height: 0 });

  // Measure the host, not the panel. A view is now rendered at two very
  // different widths (~420px in the side rail, the whole stage in the centre)
  // and it can be resized by a split, a sidebar drag or a window resize without
  // any of them firing `window.resize`, so the panel has to be told.
  useEffect(() => {
    const el = hostRef.current;
    if (!el) return;
    const apply = (width: number, height: number) => {
      // Sub-pixel jitter is not a size change; without this guard a fractional
      // layout would re-render the panel on every observer tick.
      setSize(prev => (
        Math.abs(prev.width - width) < 1 && Math.abs(prev.height - height) < 1
          ? prev
          : { width, height }
      ));
    };
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) apply(entry.contentRect.width, entry.contentRect.height);
    });
    observer.observe(el);
    // The observer's first callback is asynchronous; a panel that needs a size
    // during its own first render (a canvas) gets a synchronous one here, and
    // an environment without layout reports 0 rather than throwing.
    const rect = el.getBoundingClientRect();
    apply(rect.width, rect.height);
    return () => observer.disconnect();
  }, []);

  return (
    <div
      ref={hostRef}
      data-testid="view-tab-host"
      data-view-id={id}
      data-view-width={Math.round(size.width)}
      data-view-height={Math.round(size.height)}
      style={{
        // Width contract, same rule as the editor pane above it: take the
        // cross size from the parent, never from a width of your own. A single
        // level that sizes itself is what strands a canvas at a stale measured
        // width while the rest of the pane keeps filling.
        flex: 1, minWidth: 0, minHeight: 0, width: '100%', height: '100%',
        display: 'flex', flexDirection: 'column', overflow: 'hidden',
        background: 'var(--bg-base)',
      }}
    >
      {definition ? (
        <ViewErrorBoundary name={definition.boundary ?? definition.name}>
          {definition.render({
            path,
            id,
            name: name || definition.name,
            onClose,
            width: size.width,
            height: size.height,
            placement,
          })}
        </ViewErrorBoundary>
      ) : (
        <UnknownView id={id} onClose={onClose} />
      )}
    </div>
  );
}

export default memo(ViewTabHost);
