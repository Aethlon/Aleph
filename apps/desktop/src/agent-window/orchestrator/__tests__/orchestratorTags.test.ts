import { describe, expect, it } from 'vitest';
import {
  findTagToken,
  insertProjectTag,
  projectSlug,
  removeProjectTag,
  taggedProjects,
  type TagProject,
} from '../orchestratorTags';

const projects: TagProject[] = [
  { id: '1', name: 'HARU', path: 'C:\\work\\HARU' },
  { id: '2', name: 'Latic Studio', path: 'C:\\work\\latic-studio' },
  { id: '3', name: 'nori', path: 'C:\\work\\nori' },
];

describe('orchestrator project tags', () => {
  it('slugs names for stable tags', () => {
    expect(projectSlug('Latic Studio')).toBe('Latic-Studio');
    expect(projectSlug('HARU')).toBe('HARU');
  });

  it('finds the active hash token at the caret', () => {
    expect(findTagToken('Fix auth in #Lat', 16)).toEqual({ start: 12, query: 'Lat' });
    expect(findTagToken('Fix auth', 8)).toBeNull();
    expect(findTagToken('a #HARU b', 9)).toBeNull();
  });

  it('replaces a partial tag and keeps the caret after it', () => {
    const result = insertProjectTag('Fix auth in #Lat', 16, 'Latic Studio');
    expect(result.text).toBe('Fix auth in #Latic-Studio ');
    expect(result.caret).toBe(result.text.length);
  });

  it('inserts a tag when no hash token is active', () => {
    const result = insertProjectTag('Fix auth', 8, 'HARU');
    expect(result.text).toBe('Fix auth#HARU ');
  });

  it('resolves tagged projects by name or folder', () => {
    const tagged = taggedProjects('Ship #HARU and #latic-studio, then #nori', projects);
    expect(tagged.map((project) => project.name)).toEqual(['HARU', 'Latic Studio', 'nori']);
    expect(taggedProjects('#HARU #HARU', projects)).toHaveLength(1);
    expect(taggedProjects('no tags here', projects)).toEqual([]);
  });

  it('removes one tag without touching the rest', () => {
    expect(removeProjectTag('Ship #HARU and #nori', 'HARU')).toBe('Ship and #nori');
  });
});
