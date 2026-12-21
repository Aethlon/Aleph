import { invoke } from '../transport';
import type { HarnessTaskSection } from './harness';

export interface CrewNotificationSummary {
  text: string;
  ts: number;
  unread: number;
}

/**
 * Latest assistant message and unread count for a crew member's durable
 * thread. Best-effort: a missing thread or unavailable transport resolves to
 * null instead of breaking the rail.
 */
export async function crewNotificationSummary(
  dir: string,
  threadId: string,
  seenAtMs: number,
): Promise<CrewNotificationSummary | null> {
  if (!dir.trim() || !threadId.trim()) return null;
  try {
    const sections = await invoke<HarnessTaskSection[]>('harness_project_thread', {
      dir,
      threadId,
      sessionId: undefined,
    });
    if (!Array.isArray(sections)) return null;
    let latest: { text: string; ts: number } | null = null;
    let unread = 0;
    for (const section of sections) {
      if (!section || !Array.isArray(section.messages)) continue;
      for (const message of section.messages) {
        if (!message || message.role !== 'assistant') continue;
        const text = typeof message.content === 'string' ? message.content.trim() : '';
        if (!text) continue;
        const ts =
          typeof message.ts === 'number' && Number.isFinite(message.ts)
            ? message.ts
            : section.ended_at_ms ?? section.started_at_ms ?? 0;
        if (!latest || ts >= latest.ts) latest = { text, ts };
        if (ts > seenAtMs) unread += 1;
      }
    }
    if (!latest) return null;
    return { text: latest.text, ts: latest.ts, unread };
  } catch {
    return null;
  }
}
