import { describe, expect, it } from 'vitest';
import {
  WORKBENCH_INVENTORY,
  countWorkbenchEntries,
  workbenchEntry,
} from '../registry/inventory';

const workbenchFiles = import.meta.glob('../**/*.{ts,tsx}', { eager: false });

describe('workbench inventory', () => {
  it('has one entry per canonical name', () => {
    const names = WORKBENCH_INVENTORY.map((entry) => entry.name);
    expect(new Set(names).size).toBe(names.length);
  });

  it('accounts for every entry in exactly one status bucket', () => {
    const counts = countWorkbenchEntries();
    expect(counts.canonical + counts.adapter + counts.surface + counts.missing).toBe(
      WORKBENCH_INVENTORY.length,
    );
    expect(counts).toEqual({ canonical: 25, adapter: 5, surface: 0, missing: 0 });
  });

  it('points every entry at a file that exists', () => {
    const missing = WORKBENCH_INVENTORY.filter(
      (entry) => !(`../${entry.file}` in workbenchFiles),
    ).map((entry) => `${entry.name} -> ${entry.file}`);
    expect(missing).toEqual([]);
  });

  it('looks entries up by name', () => {
    expect(workbenchEntry('SurfaceHost')?.status).toBe('adapter');
    expect(workbenchEntry('ActivityBar')?.status).toBe('canonical');
    expect(workbenchEntry('Nope')).toBeNull();
  });
});
