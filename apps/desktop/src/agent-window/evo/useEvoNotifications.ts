import { useEffect, useRef } from 'react';
import { toast } from 'sonner';
import { listen } from '../../lib/transport';
import { readCompletionNotifications, showDesktopNotification } from '../../lib/completionAlerts';
import { shortEvoScope, splitEvoScope } from './scope';
import { useEvoStore, type EvoChangePayload } from './evoStore';

export const EVO_STRATEGY_UPDATED_EVENT = 'evo.strategy.updated';

export type EvoStrategyUpdatedPayload = EvoChangePayload;

const NOTIFY_KINDS = new Set(['promoted', 'rolled_back', 'auto_rollback']);
const SEEN_CAP = 64;

function payloadRecord(payload: unknown): Record<string, unknown> | null {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return null;
  const outer = payload as Record<string, unknown>;
  const inner =
    outer.payload && typeof outer.payload === 'object' && !Array.isArray(outer.payload)
      ? (outer.payload as Record<string, unknown>)
      : null;
  return inner && typeof outer.kind !== 'string' ? { ...outer, ...inner } : outer;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value.trim() : '';
}

/**
 * Quiet sync-note text for an `evo.strategy.updated` payload. Only actual
 * strategy changes (promoted / rolled back / auto-rolled back) notify; rejected
 * reports and episode updates stay visible in the EVO panel instead of
 * spamming the notice stack.
 */
export function formatEvoNotification(payload: unknown): string | null {
  const record = payloadRecord(payload);
  if (!record) return null;
  const kind = text(record.kind);
  if (!NOTIFY_KINDS.has(kind)) return null;
  const strategy =
    text(record.strategy_name) || text(record.strategy_id) || 'strategy';
  const scope = shortEvoScope(text(record.scope));
  if (kind === 'promoted') {
    return scope ? `EVO promoted ${strategy} for ${scope}` : `EVO promoted ${strategy}`;
  }
  if (kind === 'auto_rollback') {
    return `EVO auto-rolled back to ${strategy}`;
  }
  return `EVO rolled back to ${strategy}`;
}

/** Stable dedupe key for one strategy-change event. */
export function evoNotificationKey(payload: unknown): string | null {
  const record = payloadRecord(payload);
  if (!record) return null;
  const kind = text(record.kind);
  if (!NOTIFY_KINDS.has(kind)) return null;
  if (typeof record.__haru_seq === 'number' && Number.isFinite(record.__haru_seq)) {
    return `seq:${record.__haru_seq}`;
  }
  return [
    text(record.scope),
    kind,
    text(record.strategy_id) || text(record.strategy_name),
    text(record.previous_strategy_id) || text(record.previous_strategy_name),
    typeof record.timestamp_ms === 'number' ? String(record.timestamp_ms) : '',
  ].join('|');
}

/** Stable key for every EVO event, including non-notifying reports. */
function evoEventKey(payload: unknown): string | null {
  const record = payloadRecord(payload);
  if (!record) return null;
  if (typeof record.__haru_seq === 'number' && Number.isFinite(record.__haru_seq)) {
    return `seq:${record.__haru_seq}`;
  }
  const kind = text(record.kind);
  if (!kind) return null;
  return [
    text(record.scope),
    kind,
    text(record.strategy_id) || text(record.strategy_name),
    text(record.previous_strategy_id) || text(record.previous_strategy_name),
    typeof record.timestamp_ms === 'number' ? String(record.timestamp_ms) : '',
    text(record.message),
  ].join('|');
}

/**
 * Mount once in the ADE shell. Listens for `evo.strategy.updated` on the
 * transport (canonical bus name; Tauri wire name is `evo-strategy-updated`),
 * records the latest change for the dashboard/unseen marker, refreshes live
 * EVO surfaces, and surfaces strategy changes as a notice with a View EVO
 * action.
 */
export function useEvoNotifications(): void {
  const seenRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    const onPayload = (payload: EvoStrategyUpdatedPayload) => {
      if (disposed) return;
      const record = payloadRecord(payload);
      if (!record) return;
      const message = formatEvoNotification(payload);
      const key = evoNotificationKey(payload);
      const eventKey = key ?? evoEventKey(payload);
      if (!eventKey) return;
      if (seenRef.current.has(eventKey)) return;
      seenRef.current.add(eventKey);
      if (seenRef.current.size > SEEN_CAP) {
        const oldest = seenRef.current.values().next().value;
        if (oldest !== undefined) seenRef.current.delete(oldest);
      }
      if (!message || !key) {
        useEvoStore.getState().recordEvent(payload, eventKey, false);
        return;
      }
      useEvoStore.getState().recordEvent(payload, key, true);
      const { dir, botId } = splitEvoScope(text(record.scope));
      toast.info('EVO updated instructions', {
        id: `evo:${key}`,
        description: message,
        duration: 8000,
        action: {
          label: 'View EVO',
          onClick: () => {
            useEvoStore.getState().openPanel({
              dir,
              botId,
              threadId: null,
              focus: 'history',
            });
          },
        },
      });
      // OS-level notification while the agent window is in the background;
      // the in-app notice above covers the focused window.
      if (readCompletionNotifications()) {
        void showDesktopNotification(
          'EVO updated instructions',
          message,
          key,
        );
      }
    };

    void listen<EvoStrategyUpdatedPayload>(EVO_STRATEGY_UPDATED_EVENT, onPayload)
      .then((off) => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => {
        /* transport listener unavailable outside Tauri; stay quiet */
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);
}
