/**
 * One in-flight send guard per project + thread.
 *
 * The IDE chat (`ChatPanel` via `useCanonicalThread`) and the ADE conversation
 * (`ConversationView`) can both submit into the same thread. Each surface used
 * to keep its own local `busy` ref, so a fast double submit (or one prompt from
 * each surface) started two sessions for one thread. This module-level set is
 * the shared lock: the first caller wins, every other caller gets `null` and
 * must no-op instead of calling `harness_start_task` again.
 *
 * It is deliberately not a store: the lock is process-local, synchronous and
 * needs no render. A release is idempotent so a `finally` is always safe.
 */
const inFlight = new Map<string, string>();

function normalized(value: string | null | undefined): string {
  return (value ?? '').trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

export function threadSendKey(
  projectDir: string | null | undefined,
  threadId: string | null | undefined,
): string {
  return `${normalized(projectDir)}\u0000${threadId ?? 'new'}`;
}

/** Acquire the lock for a thread, or null when a send is already in flight. */
export function acquireThreadSend(
  projectDir: string | null | undefined,
  threadId: string | null | undefined,
  prompt = '',
): (() => void) | null {
  const key = threadSendKey(projectDir, threadId);
  if (inFlight.has(key)) return null;
  inFlight.set(key, prompt);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    inFlight.delete(key);
  };
}

export function isThreadSendInFlight(
  projectDir: string | null | undefined,
  threadId: string | null | undefined,
): boolean {
  return inFlight.has(threadSendKey(projectDir, threadId));
}

/** The prompt that currently owns the lock, for a useful duplicate message. */
export function threadSendInFlightPrompt(
  projectDir: string | null | undefined,
  threadId: string | null | undefined,
): string | null {
  return inFlight.get(threadSendKey(projectDir, threadId)) ?? null;
}

export function duplicateSendMessage(
  projectDir: string | null | undefined,
  threadId: string | null | undefined,
): string {
  const prompt = threadSendInFlightPrompt(projectDir, threadId);
  return prompt
    ? `A message is already being sent to this thread: "${prompt.slice(0, 80)}".`
    : 'A message is already being sent to this thread.';
}

/** Test-only: drop every lock. */
export function resetThreadSendGuardsForTests(): void {
  inFlight.clear();
}
