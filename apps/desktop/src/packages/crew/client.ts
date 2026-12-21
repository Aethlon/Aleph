/**
 * The Crew client: typed wrappers over the `crew_*` Tauri commands and the
 * `haru:crew-*` events.
 *
 * This is the ONLY module the Crew UI uses to reach the backend. It never
 * fetches the HARU server itself and never sees the bearer token - the Rust
 * `crew` module owns both. Failures are normalized to {@link CrewError}, so a
 * view can branch on `kind` instead of parsing error strings.
 */

import { invoke, listen, type InvokeArgs, type UnlistenFn } from '../../lib/transport';
import {
  CrewError,
  toCrewError,
  type CrewAgent,
  type CrewAgentDraft,
  type CrewAgentPatch,
  type CrewEventPayload,
  type CrewFireResult,
  type CrewServerStatus,
  type CrewSettingsInfo,
  type CrewStreamState,
  type CrewTask,
  type CrewTaskAccepted,
  type CrewTaskDraft,
  type CrewTrigger,
  type CrewTriggerDraft,
  type CrewTriggerEnvelope,
  type CrewTriggerPatch,
  type LocalBotPatch,
  type LocalBotProfile,
  type LocalBotRunResult,
  type LocalBotTask,
} from './types';

/** Event names emitted by the Rust crew module. */
export const CREW_EVENT_NAMES = {
  event: 'haru:crew-event',
  streamState: 'haru:crew-stream-state',
} as const;

async function call<T>(command: string, args?: InvokeArgs): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (cause) {
    throw toCrewError(cause);
  }
}

/**
 * Local device bot commands reject with plain Rust strings, so normalize those
 * to the `local` kind while keeping serialized CrewError payloads intact.
 */
async function localCall<T>(command: string, args?: InvokeArgs): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (cause) {
    if (typeof cause === 'string' || cause instanceof Error) {
      const error = toCrewError(cause);
      throw new CrewError({ kind: 'local', message: error.message });
    }
    throw toCrewError(cause);
  }
}

// -- connection settings -----------------------------------------------------

/** Base URL plus whether a token exists - never the token. */
export function crewGetSettings(): Promise<CrewSettingsInfo> {
  return call<CrewSettingsInfo>('crew_get_settings');
}

/**
 * Save the server address and, when `token` is provided, the token.
 * `token: undefined` keeps the stored one; `''` clears it.
 */
export function crewSaveSettings(baseUrl: string, token?: string): Promise<CrewSettingsInfo> {
  return call<CrewSettingsInfo>('crew_save_settings', { baseUrl, token });
}

export function crewClearToken(): Promise<CrewSettingsInfo> {
  return call<CrewSettingsInfo>('crew_clear_token');
}

/** One authenticated list call; rejects with the typed CrewError. */
export function crewCheck(): Promise<CrewServerStatus> {
  return call<CrewServerStatus>('crew_check');
}

// -- agents ------------------------------------------------------------------

export function crewListAgents(): Promise<CrewAgent[]> {
  return call<CrewAgent[]>('crew_list_agents');
}

export function crewCreateAgent(draft: CrewAgentDraft): Promise<CrewAgent> {
  return call<CrewAgent>('crew_create_agent', { draft });
}

export function crewGetAgent(id: string): Promise<CrewAgent> {
  return call<CrewAgent>('crew_get_agent', { id });
}

export function crewUpdateAgent(id: string, patch: CrewAgentPatch): Promise<CrewAgent> {
  return call<CrewAgent>('crew_update_agent', { id, patch });
}

export function crewDeleteAgent(id: string): Promise<boolean> {
  return call<boolean>('crew_delete_agent', { id });
}

// -- tasks -------------------------------------------------------------------

export function crewListTasks(agentId: string): Promise<CrewTask[]> {
  return call<CrewTask[]>('crew_list_tasks', { agentId });
}

export function crewSendTask(agentId: string, draft: CrewTaskDraft): Promise<CrewTaskAccepted> {
  return call<CrewTaskAccepted>('crew_send_task', { agentId, draft });
}

export function crewCancelTask(taskId: string): Promise<boolean> {
  return call<boolean>('crew_cancel_task', { taskId });
}

// -- triggers ----------------------------------------------------------------

export function crewListTriggers(): Promise<CrewTrigger[]> {
  return call<CrewTrigger[]>('crew_list_triggers');
}

export function crewCreateTrigger(draft: CrewTriggerDraft): Promise<CrewTriggerEnvelope> {
  return call<CrewTriggerEnvelope>('crew_create_trigger', { draft });
}

export function crewUpdateTrigger(
  id: string,
  patch: CrewTriggerPatch,
): Promise<CrewTriggerEnvelope> {
  return call<CrewTriggerEnvelope>('crew_update_trigger', { id, patch });
}

export function crewDeleteTrigger(id: string): Promise<boolean> {
  return call<boolean>('crew_delete_trigger', { id });
}

export function crewFireTrigger(id: string): Promise<CrewFireResult> {
  return call<CrewFireResult>('crew_fire_trigger', { id });
}

// -- local device profiles ---------------------------------------------------

/** List persistent Crew profiles stored on this device. */
export function localListBots(): Promise<LocalBotProfile[]> {
  return localCall<LocalBotProfile[]>('bot_list');
}

export function localUpdateBot(id: string, patch: LocalBotPatch): Promise<LocalBotProfile> {
  return localCall<LocalBotProfile>('bot_update', { id, patch });
}

export function localDeleteBot(id: string): Promise<boolean> {
  return localCall<boolean>('bot_delete', { id });
}

/** Start one local bot run; `bot_run` keeps the bot's own thread. */
export function localRunBot(id: string, task: string): Promise<LocalBotRunResult> {
  return localCall<LocalBotRunResult>('bot_run', { id, task });
}

/** List local bot tasks, optionally scoped to one bot. */
export function localListTasks(botId?: string): Promise<LocalBotTask[]> {
  return localCall<LocalBotTask[]>('bot_tasks', botId ? { botId } : {});
}

export function localCancelTask(taskId: string): Promise<boolean> {
  return localCall<boolean>('bot_cancel_task', { taskId });
}

export function localRetryTask(taskId: string): Promise<LocalBotRunResult> {
  return localCall<LocalBotRunResult>('bot_retry_task', { taskId });
}

// -- live events -------------------------------------------------------------

/** Start forwarding one agent's SSE stream into this window. */
export function crewSubscribeEvents(agentId: string): Promise<void> {
  return call<void>('crew_subscribe_events', { agentId });
}

/** Stop forwarding that agent's stream; resolves to whether one ran. */
export function crewUnsubscribeEvents(agentId: string): Promise<boolean> {
  return call<boolean>('crew_unsubscribe_events', { agentId });
}

export interface CrewEventHandlers {
  onEvent?: (payload: CrewEventPayload) => void;
  onStreamState?: (state: CrewStreamState) => void;
}

/**
 * Subscribe to the Crew event bus. Resolves with one unsubscribe that detaches
 * both listeners; a rejected listen detaches whatever already attached.
 */
export async function listenCrewEvents(handlers: CrewEventHandlers): Promise<UnlistenFn> {
  const attached: UnlistenFn[] = [];
  try {
    if (handlers.onEvent) {
      attached.push(
        await listen<CrewEventPayload>(CREW_EVENT_NAMES.event, (payload) =>
          handlers.onEvent?.(payload),
        ),
      );
    }
    if (handlers.onStreamState) {
      attached.push(
        await listen<CrewStreamState>(CREW_EVENT_NAMES.streamState, (state) =>
          handlers.onStreamState?.(state),
        ),
      );
    }
  } catch (cause) {
    for (const off of attached) off();
    throw toCrewError(cause);
  }
  return () => {
    for (const off of attached) off();
  };
}
