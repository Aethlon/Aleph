import { useEffect } from 'react';
import { toast } from 'sonner';
import { globalEventBus } from '../lib/agent/stream/event-bus';
import {
  claimNotification,
  completionNotificationKey,
  isHistoricalNotificationTs,
  markNotificationSeen,
  playCompletionChime,
  readCompletionNotifications,
  readCompletionSound,
  showCompletionNotification,
  unlockCompletionAudio,
} from '../lib/completionAlerts';

function field(payload: unknown, key: string): unknown {
  if (!payload || typeof payload !== 'object') return undefined;
  const outer = payload as Record<string, unknown>;
  const inner = outer.payload && typeof outer.payload === 'object'
    ? (outer.payload as Record<string, unknown>)
    : undefined;
  return outer[key] ?? inner?.[key];
}

function numberField(payload: unknown, key: string): number | undefined {
  const value = field(payload, key);
  if (typeof value === 'number') return Number.isFinite(value) ? value : undefined;
  if (typeof value === 'string' && value.trim()) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : undefined;
  }
  return undefined;
}

function cleanText(value: unknown, fallback: string): string {
  if (typeof value !== 'string') return fallback;
  const text = value
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/[#*`>[\]]/g, '')
    .replace(/\s+/g, ' ')
    .trim();
  return text ? text.slice(0, 160) : fallback;
}

/**
 * One alert per FAILED run, wherever the person is in the agent window. A
 * completed run stays silent by design: its result is already in the
 * transcript, so the "run complete" toast was only noise. The event bridge is
 * the source of truth; the preference is read at event time so a Settings
 * toggle applies without remounting.
 *
 * The bridge also replays durable history into this bus at boot (its cursor
 * is per-window, so a new window replays from sequence 0) and on focus
 * regain. Two guards keep that history silent, while live failures still
 * alert: an event stamped well before this window booted is marked seen and
 * skipped, and every alert is claimed in the persisted ledger keyed by
 * outcome + session + terminal sequence, so the same error can never toast
 * twice across launches. A new run has a new sequence and alerts normally.
 */
export function useCompletionAlerts(): void {
  useEffect(() => {
    const alert = (payload: unknown) => {
      const sessionId = String(field(payload, 'session_id') ?? field(payload, 'sessionId') ?? '');
      if (!sessionId) return;

      const title = 'Agent run failed';
      const body = cleanText(field(payload, 'message') ?? field(payload, 'error'), 'The agent stopped with an error.');

      const tsMs = numberField(payload, '__haru_ts')
        ?? numberField(payload, 'ts_ms')
        ?? numberField(payload, 'ts')
        ?? numberField(payload, 'timestamp');
      const key = completionNotificationKey({
        outcome: 'error',
        sessionId,
        seq: numberField(payload, '__haru_seq'),
        tsMs,
        body,
      });

      if (isHistoricalNotificationTs(tsMs)) {
        markNotificationSeen(key);
        return;
      }

      const wantSound = readCompletionSound();
      const wantNotifications = readCompletionNotifications();
      if (!wantSound && !wantNotifications) return;
      if (!claimNotification(key)) return;

      if (wantSound) playCompletionChime(false);
      if (!wantNotifications) return;

      toast.error(title, {
        id: key,
        description: body,
        duration: 6500,
      });
      void showCompletionNotification(
        title,
        body,
        false,
        key,
      );
    };

    // The first gesture unlocks the audio context; without it a chime after a
    // long run would be silently dropped by the webview's autoplay policy.
    window.addEventListener('pointerdown', unlockCompletionAudio, { once: true });
    window.addEventListener('keydown', unlockCompletionAudio, { once: true });

    const offs = [
      globalEventBus.on('session.error', (payload) => alert(payload)),
    ];
    return () => {
      window.removeEventListener('pointerdown', unlockCompletionAudio);
      window.removeEventListener('keydown', unlockCompletionAudio);
      for (const off of offs) off();
    };
  }, []);
}
