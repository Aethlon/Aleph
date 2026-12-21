import { botList, botTasks } from '../../lib/api/bots';
import { bugHunterList } from '../../lib/api/bugHunter';
import { scheduledTasksList } from '../../lib/api/scheduledTasks';
import { scmListPullRequests } from '../../lib/api/scm';
import type { ConversationItem } from '../conversations/useConversations';
import { buildInboxCards } from './inboxModel';

/** Same key InboxView uses for its read/unread card ids. */
export const INBOX_SEEN_KEY = 'haru:inbox-seen-v1';

function readSeen(): Set<string> {
  try {
    const raw = localStorage.getItem(INBOX_SEEN_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return new Set(
      Array.isArray(parsed)
        ? parsed.filter((id): id is string => typeof id === 'string')
        : [],
    );
  } catch {
    return new Set();
  }
}

/**
 * Count unread Inbox cards for the rail badge. Mirrors InboxView's card builder
 * and its persisted seen set so the badge matches the Inbox "unread" counter.
 */
export async function inboxUnreadCount(
  conversations: ConversationItem[],
  activeProjectDir: string | null,
  now: number = Date.now(),
): Promise<number> {
  try {
    const [prs, bots, tasks, automations, findings] = await Promise.allSettled([
      scmListPullRequests('open'),
      botList(),
      botTasks(),
      scheduledTasksList(),
      bugHunterList(),
    ]);
    const cards = buildInboxCards({
      prs: prs.status === 'fulfilled' && Array.isArray(prs.value) ? prs.value : [],
      bots: bots.status === 'fulfilled' && Array.isArray(bots.value) ? bots.value : [],
      crewTasks:
        tasks.status === 'fulfilled' && Array.isArray(tasks.value) ? tasks.value : [],
      scheduledTasks:
        automations.status === 'fulfilled' && Array.isArray(automations.value)
          ? automations.value
          : [],
      findings:
        findings.status === 'fulfilled' && Array.isArray(findings.value)
          ? findings.value
          : [],
      conversations,
      activeProjectDir,
      now,
    });
    const seen = readSeen();
    return cards.filter((card) => !seen.has(card.id)).length;
  } catch {
    return 0;
  }
}
