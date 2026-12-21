import { useCallback, useEffect, useRef, useState } from 'react';
import ComponentDiagram from '../../components/ComponentDiagram';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { componentRead, invalidateComponentRead, type ComponentFile } from '../../lib/api/components';

export interface InlineComponentPreviewProps {
  root: string;
  id: string;
  onOpenComponent?: (id: string) => void;
  onRequestChange?: (promptText: string) => void | Promise<void>;
}

/** How far outside the viewport a card may be before it starts reading. */
const MOUNT_MARGIN = '600px 0px';

/**
 * One component card inside a conversation. A long thread can hold dozens of
 * them, and each mounted diagram reads the component and spins up an iframe -
 * so the read and the diagram are deferred until the card is near the
 * viewport. Scrolling it into range mounts it once; it is never unmounted by
 * this observer afterwards (the transcript keeps its state).
 */
export default function InlineComponentPreview({
  root,
  id,
  onOpenComponent,
  onRequestChange,
}: InlineComponentPreviewProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [nearViewport, setNearViewport] = useState(false);
  const [files, setFiles] = useState<ComponentFile[]>([]);
  const [title, setTitle] = useState(id);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  // The read itself is cached in `lib/api/components` (shared across every
  // inline preview and the Canvas), so re-selecting an unchanged component
  // does not re-fetch its files. `revision` forces exactly one fresh read.
  const readSeq = useRef(0);

  useEffect(() => {
    const element = hostRef.current;
    if (!element || typeof IntersectionObserver === 'undefined') {
      setNearViewport(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        setNearViewport(true);
        observer.disconnect();
      },
      { rootMargin: MOUNT_MARGIN },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const reload = useCallback(() => {
    invalidateComponentRead(root, id);
    setRevision((value) => value + 1);
  }, [id, root]);

  useEffect(() => {
    if (!nearViewport) return;
    let active = true;
    const seq = ++readSeq.current;
    setLoading(true);
    setError(null);
    void componentRead(root, id)
      .then((component) => {
        // A slower read for a previous target must never win.
        if (!active || seq !== readSeq.current) return;
        setFiles(component.files ?? []);
        setTitle(component.info?.name?.trim() || id);
        setLoading(false);
      })
      .catch((cause: unknown) => {
        if (!active || seq !== readSeq.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
        setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [root, id, revision, nearViewport]);

  // One listener per target: a saved event only invalidates the matching cache
  // entry, so unrelated saves do not re-fetch these files.
  useEffect(() => {
    const off = globalEventBus.on('component.saved', (payload) => {
      const savedId = (payload as { id?: string } | undefined)?.id;
      if (savedId && savedId !== id) return;
      reload();
    });
    return off;
  }, [id, reload]);

  return (
    <div ref={hostRef} className="pc-inline-host">
      {nearViewport ? (
        <ComponentDiagram
          title={title}
          subtitle={`.haru/components/${id}`}
          files={files}
          loading={loading}
          error={error}
          onReload={reload}
          onOpenInCanvas={onOpenComponent ? () => onOpenComponent(id) : undefined}
          onRequestChange={onRequestChange}
        />
      ) : (
        <div className="pc-inline-placeholder" aria-hidden="true">
          Component preview
        </div>
      )}
    </div>
  );
}
