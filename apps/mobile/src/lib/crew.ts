import type { ImageSourcePropType } from 'react-native';

export type CrewMemberId = 'mochi' | 'nova' | 'ember' | 'sprout' | 'puff';

export interface CrewMember {
  id: CrewMemberId;
  name: string;
  tagline: string;
  idle: ImageSourcePropType;
}

export const CREW_MEMBERS: readonly CrewMember[] = [
  {
    id: 'mochi',
    name: 'Mochi',
    tagline: 'keeps the inbox calm',
    idle: require('../../assets/crew/mochi-idle.webp'),
  },
  {
    id: 'nova',
    name: 'Nova',
    tagline: 'maps the whole board',
    idle: require('../../assets/crew/nova-idle.webp'),
  },
  {
    id: 'ember',
    name: 'Ember',
    tagline: 'ships the hot fix',
    idle: require('../../assets/crew/ember-idle.webp'),
  },
  {
    id: 'sprout',
    name: 'Sprout',
    tagline: 'grows the long project',
    idle: require('../../assets/crew/sprout-idle.webp'),
  },
  {
    id: 'puff',
    name: 'Puff',
    tagline: 'floats between threads',
    idle: require('../../assets/crew/puff-idle.webp'),
  },
];

function hashSeed(seed: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < seed.length; i += 1) {
    hash ^= seed.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash >>> 0;
}

export function crewMemberFor(idOrName?: string | null): CrewMember {
  const clean = (idOrName || '').trim().toLowerCase();
  if (clean) {
    const byName = CREW_MEMBERS.find((m) => clean.includes(m.id));
    if (byName) return byName;
  }
  return CREW_MEMBERS[hashSeed(clean || 'crew') % CREW_MEMBERS.length]!;
}
