import type { HarnessTaskSection } from '../../lib/api/harness';

export interface HistoryTurnMessage {
  role: string;
  content: string;
}

const INCOMPLETE_STATUSES = new Set(['failed', 'aborted', 'cancelled', 'running']);

/**
 * Assemble clean conversation history for follow-up runs in a thread.
 *
 * Only completed turns that actually produced an assistant reply are included so
 * interrupted, failed, or dangling unanswered user prompts never bleed into a
 * subsequent turn as unfinished instructions.
 */
export function buildFollowUpHistory(
  sections: HarnessTaskSection[],
  fallbackMessages: { role: string; content: string }[],
): HistoryTurnMessage[] {
  if (sections.length > 0) {
    const out: HistoryTurnMessage[] = [];
    for (const section of sections) {
      if (INCOMPLETE_STATUSES.has(section.status)) continue;
      const msgs = section.messages ?? [];
      const hasReply = msgs.some((m) => m.role === 'assistant' && m.content.trim().length > 0);
      if (!hasReply) continue;

      let lastReplyIdx = -1;
      for (let i = msgs.length - 1; i >= 0; i -= 1) {
        if (msgs[i].role === 'assistant' && msgs[i].content.trim().length > 0) {
          lastReplyIdx = i;
          break;
        }
      }
      if (lastReplyIdx < 0) continue;

      for (let i = 0; i <= lastReplyIdx; i += 1) {
        const m = msgs[i];
        if ((m.role === 'user' || m.role === 'assistant') && m.content.trim().length > 0) {
          out.push({ role: m.role, content: m.content });
        }
      }
    }
    return out;
  }

  let lastAssistant = -1;
  for (let i = fallbackMessages.length - 1; i >= 0; i -= 1) {
    if (fallbackMessages[i].role === 'assistant' && fallbackMessages[i].content.trim().length > 0) {
      lastAssistant = i;
      break;
    }
  }
  if (lastAssistant < 0) return [];
  return fallbackMessages
    .slice(0, lastAssistant + 1)
    .filter((m) => (m.role === 'user' || m.role === 'assistant') && m.content.trim().length > 0)
    .map((m) => ({ role: m.role, content: m.content }));
}
