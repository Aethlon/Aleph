import { describe, expect, it } from 'vitest';
import { MARKDOWN_REGISTRY, getMarkdownEntry, markdownRegistryCounts } from '../registry';

describe('markdown registry', () => {
  it('maps every canonical name to a file and status', () => {
    for (const entry of MARKDOWN_REGISTRY) {
      expect(entry.name).toBeTruthy();
      expect(entry.file).toMatch(/\.(tsx?|md)$/);
      expect(['canonical', 'co-located', 'missing']).toContain(entry.status);
      expect(entry.exports.length).toBeGreaterThan(0);
    }
  });

  it('has no duplicate names', () => {
    const names = MARKDOWN_REGISTRY.map((entry) => entry.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it('counts canonical, co-located and missing entries', () => {
    const counts = markdownRegistryCounts();
    expect(counts.total).toBe(MARKDOWN_REGISTRY.length);
    expect(counts.canonical + counts['co-located'] + counts.missing).toBe(counts.total);
    expect(counts.missing).toBe(0);
    expect(counts.total).toBeGreaterThanOrEqual(15);
  });

  it('looks entries up by canonical name', () => {
    expect(getMarkdownEntry('GenUIRenderer')?.file).toBe('GenUIRenderer.tsx');
    expect(getMarkdownEntry('MarkdownRenderer')?.status).toBe('canonical');
    expect(getMarkdownEntry('nope')).toBeUndefined();
  });
});
