import { useEffect, useRef } from 'react';
import { toast } from 'sonner';
import {
  claimNotification,
  hashNotificationText,
  syncNoteNotificationKey,
} from '../lib/completionAlerts';
import { useAgentWindowStore } from './agentStore';
import { useStore } from '../store';
import { Toaster } from '../components/ui/sonner';

/**
 * The agent window's notification host (shadcn Sonner toaster).
 *
 * Every transient system message in the ADE lands in one auto-dismissing
 * toast stack:
 *
 * - `agentStore.syncNote`: send/steer/revert/checkpoint failures and the odd
 *   success note. The persisted ledger claim stops a remount from re-toasting
 *   the last note; the toast id is keyed by text so a repeat updates in place.
 * - `uiStore.notifications`: anything in the ADE that calls the IDE-wide
 *   `addNotification` (the IDE host is not mounted in this window). The
 *   bridge mirrors each new id once.
 */
function useSyncNotes(): void {
  const note = useAgentWindowStore((s) => s.syncNote);
  const stamp = useAgentWindowStore((s) => s.syncNoteTs);
  const lastStamp = useRef(0);

  useEffect(() => {
    if (!note || stamp === lastStamp.current) return;
    lastStamp.current = stamp;
    if (!claimNotification(syncNoteNotificationKey(note, stamp))) return;
    toast.info('Update from Aleph', {
      id: `sync-note:${hashNotificationText(note)}`,
      description: note,
      duration: 6000,
    });
  }, [note, stamp]);
}

function useAppNotifications(): void {
  useEffect(() => {
    const known = new Set(useStore.getState().notifications.map((entry) => entry.id));
    return useStore.subscribe((state, previous) => {
      if (state.notifications === previous.notifications) return;
      const current = new Set(state.notifications.map((entry) => entry.id));
      for (const entry of state.notifications) {
        if (known.has(entry.id)) continue;
        known.add(entry.id);
        const options = { id: `app:${entry.id}`, duration: entry.type === 'error' ? 8000 : 4500 };
        if (entry.type === 'error') toast.error(entry.message, options);
        else if (entry.type === 'success') toast.success(entry.message, options);
        else toast.info(entry.message, options);
      }
      for (const id of known) if (!current.has(id)) known.delete(id);
    });
  }, []);
}

export default function SyncNoteToast() {
  useSyncNotes();
  useAppNotifications();
  return <Toaster />;
}
