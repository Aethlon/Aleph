import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { listMcpServerDetails, MCP_RELOADED_EVENT, type McpServerDetail } from './api/mcp';

// --- MCP status - shared single poll cycle for all consumers ----------------

export type McpStatusState = 'ok' | 'warn' | 'error' | 'off';

export interface McpStatusSnapshot {
  state: McpStatusState;
  /** Servers configured but not connected. */
  errorCount: number;
  /** Total configured servers. */
  servers: number;
}

const OFF_SNAPSHOT: McpStatusSnapshot = { state: 'off', errorCount: 0, servers: 0 };

function deriveSnapshot(details: McpServerDetail[]): McpStatusSnapshot {
  const servers = details.length;
  if (servers === 0) return { ...OFF_SNAPSHOT };
  const errorCount = details.filter((d) => !d.connected).length;
  if (errorCount === servers) return { state: 'error', errorCount, servers };
  if (errorCount > 0) return { state: 'warn', errorCount, servers };
  return { state: 'ok', errorCount: 0, servers };
}

interface McpCacheEntry {
  ts: number;
  snapshot: McpStatusSnapshot;
}

let cache: McpCacheEntry | null = null;
let inFlight: Promise<McpStatusSnapshot> | null = null;
let timer: ReturnType<typeof setInterval> | null = null;
let intervalMs = Number.POSITIVE_INFINITY;
const listeners = new Set<(s: McpStatusSnapshot) => void>();

function publish(snapshot: McpStatusSnapshot) {
  cache = { ts: Date.now(), snapshot };
  listeners.forEach((l) => l(snapshot));
}

/** Poll once; failures degrade to 'off' silently (MCP is optional infra). */
export function refreshMcpStatus(): Promise<McpStatusSnapshot> {
  if (inFlight) return inFlight;
  inFlight = listMcpServerDetails()
    .then((details) => {
      const snapshot = deriveSnapshot(details);
      publish(snapshot);
      return snapshot;
    })
    .catch(() => {
      publish({ ...OFF_SNAPSHOT });
      return { ...OFF_SNAPSHOT };
    })
    .finally(() => {
      inFlight = null;
    });
  return inFlight;
}

function ensureTimer(pollMs: number) {
  // Shared cycle runs at the smallest interval any consumer asked for.
  if (timer !== null && pollMs >= intervalMs) return;
  if (timer !== null) clearInterval(timer);
  intervalMs = pollMs;
  timer = setInterval(() => { void refreshMcpStatus(); }, pollMs);
}

function maybeStopTimer() {
  if (listeners.size === 0 && timer !== null) {
    clearInterval(timer);
    timer = null;
    intervalMs = Number.POSITIVE_INFINITY;
  }
}

// The backend watches mcp.json and reconnects servers on save; a reload event
// means the snapshot is stale, so refresh instead of waiting out the poll.
let reloadSubscription: Promise<unknown> | null = null;

function ensureReloadSubscription() {
  if (reloadSubscription) return;
  reloadSubscription = listen(MCP_RELOADED_EVENT, () => {
    if (listeners.size > 0) void refreshMcpStatus();
  }).catch(() => {
    // No event channel (e.g. the window is closing) - polling still covers us.
    reloadSubscription = null;
  });
}

/**
 * Subscribe to MCP server health. Multiple consumers share one poll cycle and
 * one cached snapshot (`pollMs` default 15s). Failures are silent ? 'off'.
 */
export function useMcpStatus(pollMs = 15000): McpStatusSnapshot {
  const [snapshot, setSnapshot] = useState<McpStatusSnapshot>(() => cache?.snapshot ?? { ...OFF_SNAPSHOT });

  useEffect(() => {
    listeners.add(setSnapshot);
    const stale = !cache || Date.now() - cache.ts >= pollMs;
    if (stale) void refreshMcpStatus();
    ensureTimer(pollMs);
    ensureReloadSubscription();
    return () => {
      listeners.delete(setSnapshot);
      // Let the timer teardown settle after removal.
      setTimeout(maybeStopTimer, 0);
    };
  }, [pollMs]);

  return snapshot;
}
