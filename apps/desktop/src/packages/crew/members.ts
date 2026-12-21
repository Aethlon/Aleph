/**
 * The Crew members - six characterful idle loops a crew card wears.
 *
 * Each member is one animated WebP (15 fps, 6 s, RGBA). The files live in
 * `assets/members/` and are imported so Vite fingerprints them; a crew member
 * gets a face deterministically from its name or id, so the same member always
 * wears the same face across reloads and windows.
 */

import cetusIdle from './assets/members/cetus-idle.webp';
import akariIdle from './assets/members/akari-idle.webp';
import kitsuIdle from './assets/members/kitsu-idle.webp';
import prismIdle from './assets/members/prism-idle.webp';
import novaIdle from './assets/members/nova-idle.webp';
import emberIdle from './assets/members/ember-idle.webp';
import type { CrewAgent } from './types';

export type CrewMemberId = 'cetus' | 'akari' | 'kitsu' | 'prism' | 'nova' | 'ember';

export interface CrewMember {
  id: CrewMemberId;
  name: string;
  /** The identity line for this crew member. */
  tagline: string;
  /** Fingerprinted URL of the animated idle loop. */
  idle: string;
}

export const CREW_MEMBERS: readonly CrewMember[] = [
  { id: 'cetus', name: 'Cetus', tagline: 'Curious, adventurous and always discovering.', idle: cetusIdle },
  { id: 'akari', name: 'Akari', tagline: 'Calm, knowledgeable and thoughtful.', idle: akariIdle },
  { id: 'kitsu', name: 'Kitsu', tagline: 'Creative, clever and resourceful.', idle: kitsuIdle },
  { id: 'prism', name: 'Prism', tagline: 'Analytical, precise and methodical.', idle: prismIdle },
  { id: 'nova', name: 'Nova', tagline: 'Intelligent, adaptive and strategic.', idle: novaIdle },
  { id: 'ember', name: 'Ember', tagline: 'Energetic, determined and relentless.', idle: emberIdle },
];

const MEMBER_BY_ID = new Map<string, CrewMember>(CREW_MEMBERS.map((member) => [member.id, member]));

export function memberById(id: string): CrewMember | null {
  return MEMBER_BY_ID.get(id) ?? null;
}

/** FNV-1a over the seed: small, stable and dependency-free. */
export function hashSeed(seed: string): number {
  let hash = 0x811c9dc5;
  for (let index = 0; index < seed.length; index += 1) {
    hash ^= seed.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash >>> 0;
}

/**
 * Pick a member for a crew member. A name that mentions a member wins (so a
 * bot called "Ember triage" is Ember); otherwise the id decides, which is
 * stable even after a rename.
 */
export function memberForAgent(agent: Pick<CrewAgent, 'id' | 'name'>): CrewMember {
  const name = (agent.name ?? '').trim().toLowerCase();
  if (name) {
    const named = CREW_MEMBERS.find((member) => name.includes(member.id));
    if (named) return named;
  }
  const seed = agent.id?.trim() || name || 'crew';
  return CREW_MEMBERS[hashSeed(seed) % CREW_MEMBERS.length];
}

/** True when the environment asks for reduced motion. Missing query = false. */
export function prefersReducedMotion(
  target: Pick<Window, 'matchMedia'> | null | undefined = typeof window === 'undefined' ? null : window,
): boolean {
  if (!target || typeof target.matchMedia !== 'function') return false;
  try {
    return target.matchMedia('(prefers-reduced-motion: reduce)').matches === true;
  } catch {
    return false;
  }
}
