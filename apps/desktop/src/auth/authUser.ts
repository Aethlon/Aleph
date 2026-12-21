import { useSyncExternalStore } from 'react';
import type { AlephAuthUser } from './alephAuthApi';

/**
 * The verified Aleph account for this webview, in memory only.
 *
 * `AlephAuthGate` owns every transition (initial status check, sign-in,
 * revalidation, sign-out) and writes the verified user here before mounting
 * the authenticated subtree, so surfaces like the sidebar footer can show the
 * real user id/email without another native round-trip and without persisting
 * anything.
 */
let currentUser: AlephAuthUser | null = null;
const listeners = new Set<() => void>();

export function setAlephUser(user: AlephAuthUser | null): void {
  const next = user && user.userId ? { userId: user.userId, email: user.email ?? null } : null;
  if (
    (currentUser === null && next === null) ||
    (currentUser !== null &&
      next !== null &&
      currentUser.userId === next.userId &&
      currentUser.email === next.email)
  ) {
    return;
  }
  currentUser = next;
  for (const listener of listeners) listener();
}

export function getAlephUser(): AlephAuthUser | null {
  return currentUser;
}

export function subscribeAlephUser(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useAlephUser(): AlephAuthUser | null {
  return useSyncExternalStore(subscribeAlephUser, getAlephUser, getAlephUser);
}
