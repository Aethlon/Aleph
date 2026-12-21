import { useEffect, useRef, type ReactNode, type Ref } from 'react';
import { usePanelRef } from 'react-resizable-panels';
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from '../../packages/ui/primitives/resizable';
import { useAgentWindowStore } from '../agentStore';

/** The workspace takes its share once. Both conversations split the remainder. */
export default function ConversationLayout({ children, split, hostRef }: {
  children: ReactNode;
  split: boolean;
  hostRef: Ref<HTMLDivElement>;
}) {
  const open = useAgentWindowStore((s) => s.workspacePanelOpen);
  const panel = usePanelRef();
  const frame = useRef<number | null>(null);
  const initialWidth = useRef(useAgentWindowStore.getState().workspacePanelWidth);

  useEffect(() => {
    const target = panel.current;
    if (!target) return;
    const from = target.getSize().inPixels;
    const width = useAgentWindowStore.getState().workspacePanelWidth;
    const to = open ? width : 0;
    if (Math.abs(to - from) < 2 || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) {
      if (open) target.resize(to);
      else target.collapse();
      return;
    }
    const start = performance.now();
    const duration = 220 * Math.min(1, Math.sqrt(Math.abs(to - from) / width));
    const step = (now: number) => {
      const t = Math.max(0, Math.min(1, (now - start) / duration));
      target.resize(from + (to - from) * (1 - Math.pow(1 - t, 3)));
      if (t < 1) frame.current = requestAnimationFrame(step);
      else {
        frame.current = null;
        if (!open) target.collapse();
      }
    };
    frame.current = requestAnimationFrame(step);
    return () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
    };
  }, [open, panel]);

  return (
    <ResizablePanelGroup orientation="horizontal" resizeTargetMinimumSize={{ fine: 12, coarse: 28 }}>
      <ResizablePanel id="haru-thread-chat" minSize={split ? '55%' : '40%'} className="haw-conv-chat-panel">
        {children}
      </ResizablePanel>
      <ResizableHandle id="haru-thread-workspace-resize" aria-label="Resize workspace panel"
        disabled={!open} data-collapsed={!open || undefined} />
      <ResizablePanel id="haru-thread-workspace" panelRef={panel} collapsible collapsedSize={0}
        defaultSize={open ? initialWidth.current : 0} minSize={0}
        groupResizeBehavior="preserve-pixel-size" data-open={open || undefined}
        className={`haw-review-pane${open ? ' is-open' : ''}`}
        onResize={({ inPixels }) => {
          const store = useAgentWindowStore.getState();
          if (open && frame.current === null && inPixels >= 320 && Math.round(inPixels) !== store.workspacePanelWidth) {
            store.setWorkspacePanelWidth(inPixels);
          }
        }}>
        <div className="haw-review-drawer" ref={hostRef} />
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}
