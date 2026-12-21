import { describe, expect, it } from 'vitest';
import { getRegistryEntry, REGISTRY_COUNTS, UI_REGISTRY } from '../registry';

describe('@haru/ui registry', () => {
  it('has unique names', () => {
    const names = UI_REGISTRY.map((entry) => entry.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it('reports counts that match the entries', () => {
    expect(REGISTRY_COUNTS.total).toBe(UI_REGISTRY.length);
    expect(REGISTRY_COUNTS.exists + REGISTRY_COUNTS.alias + REGISTRY_COUNTS.missing).toBe(
      REGISTRY_COUNTS.total,
    );
  });

  it('resolves an alias to a real entry', () => {
    const dialog = getRegistryEntry('Dialog');
    expect(dialog?.status).toBe('alias');
    expect(getRegistryEntry(dialog?.aliasOf ?? '')).toBeDefined();
  });

  it('keeps missing names file-less', () => {
    for (const entry of UI_REGISTRY.filter((row) => row.status === 'missing')) {
      expect(entry.file).toBeNull();
    }
  });
});
