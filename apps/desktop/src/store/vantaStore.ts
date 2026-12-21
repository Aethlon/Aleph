import { create } from 'zustand';
import {
  vantaBootstrap,
  vantaClaims,
  type VantaAgentView,
  type VantaClaimView,
  type VantaIndexView,
  type VantaRuleView,
  type VantaTaskView,
  type VantaWorldView,
} from '../lib/api/vanta';

/**
 * Live mirror of the Vanta world (`backend/src/vanta/`).
 *
 * Distinct from `worldStore`, which mirrors the *harness* world (running
 * sessions and DAGs). Vanta is the richer layer underneath: the code graph,
 * the agent registry, resource claims, policy rules and the durable event log.
 * Both are shown; neither replaces the other.
 *
 * `null` world means "no Vanta service is open for this project", which is the
 * normal state before `openVantaWorld` resolves and a permanent one if Vanta
 * could not start. Callers render the legacy view in that case rather than an
 * error — Vanta being down must never block the IDE.
 */
interface VantaState {
  /** The project Vanta is open for, or '' when none. */
  dir: string;
  world: VantaWorldView | null;
  /** True while the initial open is in flight. */
  loading: boolean;
  /** Set when Vanta failed to open. Non-fatal; the IDE works without it. */
  error: string | null;

  open: (dir: string) => Promise<void>;
  refresh: (dir?: string) => Promise<void>;
  refreshClaims: () => Promise<void>;
  close: () => void;
}

/** Claims are polled separately because they change on every tool call. */
const CLAIMS_POLL_MS = 4000;

let claimsTimer: ReturnType<typeof setInterval> | null = null;

function stopClaimsPolling(): void {
  if (claimsTimer !== null) {
    clearInterval(claimsTimer);
    claimsTimer = null;
  }
}

export const useVantaStore = create<VantaState>((set, get) => ({
  dir: '',
  world: null,
  loading: false,
  error: null,

  open: async (dir) => {
    if (!dir) {
      get().close();
      return;
    }
    if (get().dir === dir && get().world) return;

    stopClaimsPolling();
    set({ dir, world: null, loading: true, error: null });

    try {
      // Opening the service is what makes every other vanta_* call meaningful,
      // so this is the call that has to succeed. It returns the world view
      // directly, so there is no second round trip here.
      const world = await vantaBootstrap(dir);
      // A stale response for a project we have already navigated away from
      // must not overwrite the current project's world.
      if (get().dir !== dir) return;
      set({ world, loading: false, error: null });

      stopClaimsPolling();
      claimsTimer = setInterval(() => {
        void get().refreshClaims();
      }, CLAIMS_POLL_MS);
    } catch (e) {
      // A failure for a project we already left must not blank the new one.
      if (get().dir !== dir) return;
      // Non-fatal. The IDE is fully usable without Vanta; surface the reason
      // so a failure is diagnosable rather than silently blank.
      set({ world: null, loading: false, error: e instanceof Error ? e.message : String(e) });
    }
  },

  refresh: async (dir) => {
    const target = dir ?? get().dir;
    if (!target) return;
    try {
      const { vantaWorldState } = await import('../lib/api/vanta');
      const world = await vantaWorldState(target);
      if (get().dir !== target) return;
      set({ world });
    } catch (e) {
      console.error('[vanta] refresh failed', e);
    }
  },

  refreshClaims: async () => {
    const { dir, world } = get();
    if (!dir || !world) return;
    try {
      const result = await vantaClaims(dir);
      // Re-read after the await: a world refresh (or another claims poll) may
      // have replaced it while this request was in flight, and writing the
      // pre-await snapshot back would resurrect stale agents/tasks/index.
      const current = get().world;
      if (get().dir !== dir || !current) return;
      set({ world: { ...current, claims: result.claims, conflicts: result.conflicts } });
    } catch (e) {
      console.error('[vanta] claims refresh failed', e);
    }
  },

  close: () => {
    stopClaimsPolling();
    set({ dir: '', world: null, loading: false, error: null });
  },
}));

// -- selectors --------------------------------------------------------------

export function selectVantaAgents(s: VantaState): VantaAgentView[] {
  return s.world?.agents ?? [];
}

export function selectVantaClaims(s: VantaState): VantaClaimView[] {
  return s.world?.claims ?? [];
}

export function selectVantaTasks(s: VantaState): VantaTaskView[] {
  return s.world?.tasks ?? [];
}

export function selectVantaConflicts(s: VantaState): VantaClaimView[] {
  return s.world?.conflicts ?? [];
}

export function selectVantaRules(s: VantaState): VantaRuleView[] {
  return s.world?.rules ?? [];
}

export function selectVantaIndex(s: VantaState): VantaIndexView | null {
  return s.world?.index ?? null;
}

/** True when Vanta is open and has actually indexed something. */
export function selectVantaReady(s: VantaState): boolean {
  return s.world !== null && (s.world.index.files > 0 || s.world.agents.length > 0);
}
