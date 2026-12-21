/**
 * React hooks over the Crew client.
 *
 * One hook per surface piece (roster, tasks, triggers, events, settings), each
 * owning its loading/error state so a view never has to invent one. Errors are
 * always `CrewError`, never raw invoke rejections.
 */

import { useCallback, useEffect, useReducer, useRef, useState } from 'react';
import type { UnlistenFn } from '../../lib/transport';
import * as api from './client';
import { mapLocalBotToAgent, mapLocalTaskToCrewTask } from './local';
import {
  CrewError,
  isLiveTask,
  toCrewError,
  type CrewAgent,
  type CrewEvent,
  type CrewSettingsInfo,
  type CrewStreamState,
  type CrewTask,
  type CrewTrigger,
} from './types';

// One clock for every relative label in the window: each subscribing view
// shares the same 15s tick instead of owning an interval.
const CLOCK_INTERVAL_MS = 15_000;
let clockNow = Date.now();
let clockTimer: number | null = null;
const clockListeners = new Set<() => void>();

function ensureClock(): void {
  if (clockTimer !== null) return;
  clockTimer = window.setInterval(() => {
    clockNow = Date.now();
    for (const listener of clockListeners) listener();
  }, CLOCK_INTERVAL_MS);
}

/** A ticking clock for relative labels, shared by every caller. */
export function useNow(): number {
  const [, bump] = useReducer((tick: number) => tick + 1, 0);
  useEffect(() => {
    ensureClock();
    const listener = () => bump();
    clockListeners.add(listener);
    return () => {
      clockListeners.delete(listener);
      if (clockListeners.size === 0 && clockTimer !== null) {
        window.clearInterval(clockTimer);
        clockTimer = null;
      }
    };
  }, []);
  return clockNow;
}
export interface CrewAgentsState {
  agents: CrewAgent[];
  loading: boolean;
  error: CrewError | null;
  refresh: () => Promise<void>;
}

export function useCrewAgents(): CrewAgentsState {
  const [agents, setAgents] = useState<CrewAgent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CrewError | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setAgents(await api.crewListAgents());
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { agents, loading, error, refresh };
}

/** Roster of persistent local device profiles, mapped onto `CrewAgent`. */
export function useLocalCrewAgents(): CrewAgentsState {
  const [agents, setAgents] = useState<CrewAgent[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CrewError | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const profiles = await api.localListBots();
      setAgents(profiles.map(mapLocalBotToAgent));
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { agents, loading, error, refresh };
}

export interface CrewTasksState {
  tasks: CrewTask[];
  loading: boolean;
  error: CrewError | null;
  refresh: () => Promise<void>;
}

export function useCrewTasks(agentId: string | null): CrewTasksState {
  const [tasks, setTasks] = useState<CrewTask[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<CrewError | null>(null);

  const refresh = useCallback(async () => {
    if (!agentId) {
      setTasks([]);
      setError(null);
      return;
    }
    setLoading(true);
    try {
      setTasks(await api.crewListTasks(agentId));
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
    } finally {
      setLoading(false);
    }
  }, [agentId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { tasks, loading, error, refresh };
}

/** Poll interval while a local bot task is queued/running. */
export const LOCAL_TASK_POLL_MS = 2_500;

/**
 * Tasks for one local device bot. Polls `bot_tasks` every 2.5s while any task
 * is live and clears the interval on unmount, bot change or when nothing is
 * running anymore.
 */
export function useLocalCrewTasks(botId: string | null, dir = ''): CrewTasksState {
  const [tasks, setTasks] = useState<CrewTask[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<CrewError | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(
    async (silent: boolean) => {
      if (!botId) {
        setTasks([]);
        setError(null);
        setLoading(false);
        return;
      }
      const request = ++requestRef.current;
      if (!silent) setLoading(true);
      try {
        const raw = await api.localListTasks(botId);
        if (request !== requestRef.current) return;
        setTasks(raw.map((task) => mapLocalTaskToCrewTask(task, dir)));
        setError(null);
      } catch (cause) {
        if (request !== requestRef.current) return;
        setError(toCrewError(cause));
      } finally {
        if (request === requestRef.current && !silent) setLoading(false);
      }
    },
    [botId, dir],
  );

  const refresh = useCallback(() => load(false), [load]);

  useEffect(() => {
    requestRef.current += 1;
    setTasks([]);
    setError(null);
    if (!botId) {
      setLoading(false);
      return;
    }
    void load(false);
    return () => {
      requestRef.current += 1;
    };
  }, [botId, dir, load]);

  const hasLive = tasks.some(isLiveTask);
  useEffect(() => {
    if (!botId || !hasLive) return;
    const timer = window.setInterval(() => {
      void load(true);
    }, LOCAL_TASK_POLL_MS);
    return () => window.clearInterval(timer);
  }, [botId, hasLive, load]);

  return { tasks, loading, error, refresh };
}

export interface CrewTriggersState {
  triggers: CrewTrigger[];
  loading: boolean;
  error: CrewError | null;
  /** Set when the server has no triggers route (404). */
  missing: boolean;
  refresh: () => Promise<void>;
}

export function useCrewTriggers(): CrewTriggersState {
  const [triggers, setTriggers] = useState<CrewTrigger[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CrewError | null>(null);
  const [missing, setMissing] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setTriggers(await api.crewListTriggers());
      setError(null);
      setMissing(false);
    } catch (cause) {
      const failure = toCrewError(cause);
      if (failure.kind === 'not_found') {
        setMissing(true);
        setTriggers([]);
        setError(null);
      } else {
        setError(failure);
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { triggers, loading, error, missing, refresh };
}

export interface CrewEventsState {
  events: CrewEvent[];
  streamState: 'idle' | 'connecting' | 'open' | 'error' | 'closed';
  streamError: CrewError | null;
  clear: () => void;
}

/**
 * Follow one agent's live event stream while `agentId` is selected.
 *
 * The Rust bridge is the only subscriber: this hook asks it to start, listens
 * for the forwarded events, and asks it to stop on unmount or selection change.
 * Events are filtered by agent id because the Tauri events are window-wide.
 */
export function useCrewEvents(agentId: string | null): CrewEventsState {
  const [events, setEvents] = useState<CrewEvent[]>([]);
  const [streamState, setStreamState] = useState<CrewEventsState['streamState']>('idle');
  const [streamError, setStreamError] = useState<CrewError | null>(null);
  const disposed = useRef(false);

  useEffect(() => {
    setEvents([]);
    setStreamError(null);
    if (!agentId) {
      setStreamState('idle');
      return;
    }
    disposed.current = false;
    let off: UnlistenFn | undefined;
    setStreamState('connecting');

    void (async () => {
      try {
        off = await api.listenCrewEvents({
          onEvent: (payload) => {
            if (payload.agent_id !== agentId) return;
            setEvents((previous) => [...previous.slice(-199), payload.event]);
          },
          onStreamState: (state: CrewStreamState) => {
            if (state.agent_id !== agentId) return;
            setStreamState(state.state);
            setStreamError(state.state === 'error' ? new CrewError(state.error) : null);
          },
        });
        if (disposed.current) {
          off();
          return;
        }
        await api.crewSubscribeEvents(agentId);
      } catch (cause) {
        if (!disposed.current) {
          setStreamState('error');
          setStreamError(toCrewError(cause));
        }
      }
    })();

    return () => {
      disposed.current = true;
      off?.();
      void api.crewUnsubscribeEvents(agentId).catch(() => undefined);
    };
  }, [agentId]);

  const clear = useCallback(() => setEvents([]), []);
  return { events, streamState, streamError, clear };
}

export interface CrewSettingsState {
  info: CrewSettingsInfo | null;
  loading: boolean;
  error: CrewError | null;
  refresh: () => Promise<void>;
  save: (baseUrl: string, token?: string) => Promise<void>;
  clearToken: () => Promise<void>;
}

export function useCrewSettings(): CrewSettingsState {
  const [info, setInfo] = useState<CrewSettingsInfo | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<CrewError | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setInfo(await api.crewGetSettings());
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  const save = useCallback(async (baseUrl: string, token?: string) => {
    try {
      setInfo(await api.crewSaveSettings(baseUrl, token));
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
      throw cause;
    }
  }, []);

  const clearToken = useCallback(async () => {
    try {
      setInfo(await api.crewClearToken());
      setError(null);
    } catch (cause) {
      setError(toCrewError(cause));
      throw cause;
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return { info, loading, error, refresh, save, clearToken };
}
