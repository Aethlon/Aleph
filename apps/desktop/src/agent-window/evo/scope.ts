export interface EvoScopeConversation {
  threadId: string;
  dir: string;
}

export interface EvoScopeInput {
  conversations: EvoScopeConversation[];
  openConversationId?: string | null;
  selectedProjectPath?: string | null;
  currentProjectPath?: string | null;
  lastProjectPath?: string | null;
}

function cleanPath(value: string | null | undefined): string | null {
  const trimmed = (value ?? '').trim();
  return trimmed.length > 0 ? trimmed : null;
}

/**
 * EVO scopes are normalized project directories. Prefer the open conversation's
 * project, then the selected/current project, then the last-used project path.
 */
export function resolveEvoScopeDir(input: EvoScopeInput): string {
  const openThread = input.openConversationId
    ? input.conversations.find((conversation) => conversation.threadId === input.openConversationId)
    : undefined;
  return (
    cleanPath(openThread?.dir) ??
    cleanPath(input.selectedProjectPath) ??
    cleanPath(input.currentProjectPath) ??
    cleanPath(input.lastProjectPath) ??
    '.'
  );
}

/** Short display label for a normalized scope path; empty for the `.` fallback. */
export function shortEvoScope(scope: string | null | undefined): string {
  const raw = (scope ?? '').trim();
  if (!raw || raw === '.') return '';
  const parts = raw.replace(/[\\/]+$/, '').split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? raw;
}

/** Split a composite `<project>#bot:<id>` scope into its parts. */
export function splitEvoScope(scope: string | null | undefined): {
  dir: string | null;
  botId: string | null;
} {
  const raw = (scope ?? '').trim();
  if (!raw) return { dir: null, botId: null };
  const [dir, bot] = raw.split('#bot:');
  return {
    dir: dir.trim() || null,
    botId: bot?.trim() || null,
  };
}

/** Compare two EVO scopes by their normalized project portion. */
export function sameEvoScope(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  const normalize = (value: string | null | undefined) => {
    const raw = (value ?? '').trim();
    if (!raw) return '';
    return raw
      .split('#bot:')[0]
      .replace(/\\/g, '/')
      .replace(/\/+$/, '')
      .toLowerCase();
  };
  const a = normalize(left);
  const b = normalize(right);
  return Boolean(a && b && a === b);
}
