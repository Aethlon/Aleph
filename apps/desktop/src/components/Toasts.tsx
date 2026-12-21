import { memo, useEffect, useRef } from 'react';
import { toast } from 'sonner';
import { useStore } from '../store';
import { Toaster } from './ui/sonner';

/**
 * IDE notification host backed by shadcn Sonner toasts.
 *
 * The app store keeps its `notifications` API so existing callers keep working;
 * this host mirrors every new entry into an auto-dismissing Sonner toast and
 * mounts the single `<Toaster />` for the IDE window.
 */
function emit(entry: { id: string; message: string; type: string }) {
  const duration = entry.type === 'error' ? 8000 : 4500;
  const options = { id: entry.id, duration };
  if (entry.type === 'error') toast.error(entry.message, options);
  else if (entry.type === 'success') toast.success(entry.message, options);
  else toast.info(entry.message, options);
}

function Toasts() {
  const seen = useRef<Set<string>>(new Set());

  useEffect(() => {
    const current = useStore.getState().notifications;
    for (const entry of current) {
      if (seen.current.has(entry.id)) continue;
      seen.current.add(entry.id);
      emit(entry);
    }
    return useStore.subscribe((state, previous) => {
      if (state.notifications === previous.notifications) return;
      const currentIds = new Set(state.notifications.map((entry) => entry.id));
      for (const entry of state.notifications) {
        if (seen.current.has(entry.id)) continue;
        seen.current.add(entry.id);
        emit(entry);
      }
      for (const id of seen.current) {
        if (!currentIds.has(id)) {
          seen.current.delete(id);
          toast.dismiss(id);
        }
      }
    });
  }, []);

  return <Toaster />;
}

export default memo(Toasts);
