import { create } from 'zustand';

/**
 * Shared EVO surface state.
 *
 * EVO used to live only inside the Dashboard card, so a strategy change could
 * only be noticed while that card was on screen. This store gives the event
 * listener, the dashboard card, the conversation chip and the modal one shared
 * place to record the latest change, open the panel from anywhere, and keep an
 * unseen marker until the person actually looks at the panel.
 */

export interface EvoChangePayload {
  scope?: string;
  kind?: string;
  strategy_id?: string | null;
  strategy_name?: string | null;
  previous_strategy_id?: string | null;
  previous_strategy_name?: string | null;
  generation?: number;
  bot_id?: string | null;
  genome?: Record<string, unknown> | null;
  genome_summary?: Record<string, unknown> | null;
  benchmark_verdict?: string | null;
  benchmark_message?: string | null;
  benchmark?: {
    verdict?: string | null;
    message?: string | null;
  } | null;
  message?: string;
  summary?: string;
  validated_episodes?: number;
  episodes_considered?: number;
  promoted_count?: number;
  rejected_count?: number;
  timestamp_ms?: number;
  __haru_seq?: number;
  __haru_ts?: number;
}

export interface EvoLastChange extends EvoChangePayload {
  received_at_ms: number;
}

export interface EvoPanelRequest {
  dir?: string | null;
  botId?: string | null;
  threadId?: string | null;
  focus?: 'history' | 'proposals' | 'guidance' | null;
}

const LAST_CHANGE_KEY = 'haru:evo:last-change';
const LAST_SEEN_KEY = 'haru:evo:last-seen';

interface StoredChange {
  payload: EvoChangePayload;
  key: string;
  receivedAtMs: number;
}

function readStoredChange(): StoredChange | null {
  try {
    const raw = localStorage.getItem(LAST_CHANGE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<StoredChange>;
    if (!parsed || typeof parsed !== 'object' || !parsed.payload || typeof parsed.key !== 'string') {
      return null;
    }
    return {
      payload: parsed.payload as EvoChangePayload,
      key: parsed.key,
      receivedAtMs:
        typeof parsed.receivedAtMs === 'number' && Number.isFinite(parsed.receivedAtMs)
          ? parsed.receivedAtMs
          : Date.now(),
    };
  } catch {
    return null;
  }
}

function readStoredSeen(): string | null {
  try {
    return localStorage.getItem(LAST_SEEN_KEY);
  } catch {
    return null;
  }
}

function persistChange(change: EvoLastChange | null, key: string | null): void {
  try {
    if (!change || !key) localStorage.removeItem(LAST_CHANGE_KEY);
    else localStorage.setItem(LAST_CHANGE_KEY, JSON.stringify({ payload: change, key, receivedAtMs: change.received_at_ms }));
  } catch {
    /* storage is optional */
  }
}

function persistSeen(key: string | null): void {
  try {
    if (key) localStorage.setItem(LAST_SEEN_KEY, key);
    else localStorage.removeItem(LAST_SEEN_KEY);
  } catch {
    /* storage is optional */
  }
}

const initialChange = readStoredChange();
const initialSeen = readStoredSeen();

export interface EvoStoreState {
  panel: EvoPanelRequest | null;
  lastChange: EvoLastChange | null;
  lastChangeKey: string | null;
  lastSeenKey: string | null;
  /** Bumped on every EVO event and panel close so live surfaces refetch. */
  revision: number;
  openPanel: (request?: EvoPanelRequest) => void;
  closePanel: () => void;
  recordEvent: (payload: EvoChangePayload, key: string, isChange: boolean) => void;
  bumpRevision: () => void;
}

export const useEvoStore = create<EvoStoreState>((set, get) => ({
  panel: null,
  lastChange: initialChange
    ? { ...initialChange.payload, received_at_ms: initialChange.receivedAtMs }
    : null,
  lastChangeKey: initialChange?.key ?? null,
  lastSeenKey: initialSeen,
  revision: 0,

  openPanel: (request = {}) => {
    const state = get();
    const nextSeen = state.lastChangeKey ?? state.lastSeenKey;
    if (nextSeen !== state.lastSeenKey) persistSeen(nextSeen);
    set({
      panel: {
        dir: request.dir ?? null,
        botId: request.botId ?? null,
        threadId: request.threadId ?? null,
        focus: request.focus ?? null,
      },
      lastSeenKey: nextSeen,
    });
  },

  closePanel: () => {
    set((state) => ({ panel: null, revision: state.revision + 1 }));
  },

  recordEvent: (payload, key, isChange) => {
    const state = get();
    if (!isChange) {
      set({ revision: state.revision + 1 });
      return;
    }
    const change: EvoLastChange = {
      ...payload,
      received_at_ms: Date.now(),
    };
    const seen = state.panel ? key : state.lastSeenKey;
    persistChange(change, key);
    if (seen !== state.lastSeenKey) persistSeen(seen);
    set({
      lastChange: change,
      lastChangeKey: key,
      lastSeenKey: seen,
      revision: state.revision + 1,
    });
  },

  bumpRevision: () => set((state) => ({ revision: state.revision + 1 })),
}));

/** Test helper: reset the store to a clean state without touching storage mocks. */
export function resetEvoStoreForTests(): void {
  try {
    localStorage.removeItem(LAST_CHANGE_KEY);
    localStorage.removeItem(LAST_SEEN_KEY);
  } catch {
    /* storage is optional */
  }
  useEvoStore.setState({
    panel: null,
    lastChange: null,
    lastChangeKey: null,
    lastSeenKey: null,
    revision: 0,
  });
}
