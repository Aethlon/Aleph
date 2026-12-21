import type { HarnessTaskSection } from '../../api/harness';

export interface HistoryMessage {
  role: 'user' | 'assistant';
  content: string;
}

/** The backend's context budget for replayed history, in messages. */
export const THREAD_HISTORY_LIMIT = 40;

const INCOMPLETE_STATUSES = new Set(['failed', 'aborted', 'cancelled', 'running']);

interface LooseMessage {
  role: string;
  content: string;
}

function isReplayable(message: LooseMessage | null | undefined): message is HistoryMessage {
  return (
    Boolean(message) &&
    (message!.role === 'user' || message!.role === 'assistant') &&
    typeof message!.content === 'string' &&
    message!.content.trim().length > 0
  );
}

/**
 * The single history builder for both chat surfaces.
 *
 * This replaces two divergent implementations:
 * - `buildHistory` (IDE) took the last 40 canonical messages, system rows
 *   included, and could cut a turn in half.
 * - `buildFollowUpHistory` (ADE) kept completed sections only, but had its own
 *   truncation and fallback rules.
 *
 * Rules, in order:
 * 1. Durable sections are authoritative when present. Each section is one run:
 *    incomplete runs (failed/aborted/cancelled/running) and runs with no real
 *    assistant reply are skipped, so an interrupted prompt is never replayed as
 *    an instruction. Within a completed run every user/assistant message up to
 *    its final reply is kept, which preserves the whole tool-using turn instead
 *    of only its last line.
 * 2. Without sections, the flat transcript is used. It is trimmed at the last
 *    assistant reply so a dangling user prompt is not replayed.
 * 3. The result is capped from the end at `limit` messages. Tool traces and
 *    hidden reasoning are not replayable instruction text (the history
 *    contract is role + content only); keeping complete turns is what
 *    preserves their context.
 */
export function buildThreadHistory(input: {
  sections?: HarnessTaskSection[] | null;
  messages?: LooseMessage[] | null;
  limit?: number;
}): HistoryMessage[] {
  const limit = input.limit && input.limit > 0 ? input.limit : THREAD_HISTORY_LIMIT;
  const sections = Array.isArray(input.sections) ? input.sections : [];

  if (sections.length > 0) {
    const out: HistoryMessage[] = [];
    const ordered = [...sections].sort((a, b) => (a?.task_seq ?? 0) - (b?.task_seq ?? 0));
    for (const section of ordered) {
      if (!section || typeof section !== 'object') continue;
      if (INCOMPLETE_STATUSES.has(section.status)) continue;
      const messages = Array.isArray(section.messages) ? section.messages : [];
      let lastReply = -1;
      for (let index = messages.length - 1; index >= 0; index -= 1) {
        const message = messages[index];
        if (
          message?.role === 'assistant' &&
          typeof message.content === 'string' &&
          message.content.trim().length > 0
        ) {
          lastReply = index;
          break;
        }
      }
      if (lastReply < 0) continue;
      for (let index = 0; index <= lastReply; index += 1) {
        const message = messages[index] as LooseMessage | undefined;
        if (isReplayable(message)) out.push({ role: message.role, content: message.content });
      }
    }
    return out.slice(-limit);
  }

  const flat = Array.isArray(input.messages) ? input.messages : [];
  let lastAssistant = -1;
  for (let index = flat.length - 1; index >= 0; index -= 1) {
    const message = flat[index];
    if (
      message?.role === 'assistant' &&
      typeof message.content === 'string' &&
      message.content.trim().length > 0
    ) {
      lastAssistant = index;
      break;
    }
  }
  if (lastAssistant < 0) return [];
  return flat
    .slice(0, lastAssistant + 1)
    .filter(isReplayable)
    .map((message) => ({ role: message.role, content: message.content }))
    .slice(-limit);
}
