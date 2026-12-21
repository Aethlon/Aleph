import { describe, expect, it } from 'vitest';
import { CREW_MEMBERS, hashSeed, memberById, memberForAgent, prefersReducedMotion } from '../members';

describe('crew members', () => {
  it('has six distinct members, each with an idle asset', () => {
    expect(CREW_MEMBERS).toHaveLength(6);
    expect(new Set(CREW_MEMBERS.map((member) => member.id)).size).toBe(6);
    for (const member of CREW_MEMBERS) {
      expect(member.name.length).toBeGreaterThan(0);
      expect(member.tagline.length).toBeGreaterThan(0);
      expect(typeof member.idle).toBe('string');
      expect(member.idle.length).toBeGreaterThan(0);
      expect(memberById(member.id)).toBe(member);
    }
    expect(memberById('nope')).toBeNull();
  });

  it('gives a bot the same member every time', () => {
    const agent = { id: 'agent-42', name: 'Inbox triage' };
    expect(memberForAgent(agent)).toBe(memberForAgent({ ...agent }));
  });

  it('lets a member name in the bot name win over the id hash', () => {
    expect(memberForAgent({ id: 'abc', name: 'Ember triage' }).id).toBe('ember');
    expect(memberForAgent({ id: 'abc', name: 'prism the analyst' }).id).toBe('prism');
  });

  it('spreads different ids across more than one member', () => {
    const ids = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j'];
    const picked = new Set(ids.map((id) => memberForAgent({ id, name: '' }).id));
    expect(picked.size).toBeGreaterThan(1);
    expect(hashSeed('same')).toBe(hashSeed('same'));
    expect(hashSeed('same')).not.toBe(hashSeed('other'));
  });

  it('reads reduced motion from the environment without throwing', () => {
    const matching = { matchMedia: (query: string) => ({ matches: query.includes('reduce') }) } as unknown as Window;
    const quiet = { matchMedia: () => ({ matches: false }) } as unknown as Window;
    const broken = {
      matchMedia: () => {
        throw new Error('no media');
      },
    } as unknown as Window;
    expect(prefersReducedMotion(matching)).toBe(true);
    expect(prefersReducedMotion(quiet)).toBe(false);
    expect(prefersReducedMotion(broken)).toBe(false);
    expect(prefersReducedMotion(null)).toBe(false);
  });
});
