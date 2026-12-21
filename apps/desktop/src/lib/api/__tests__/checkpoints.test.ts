import { describe, expect, it } from 'vitest';
import { defaultCheckpointLabel } from '../checkpoints';

describe('defaultCheckpointLabel', () => {
  it('always names a snapshot with a usable suffix', () => {
    const label = defaultCheckpointLabel(new Date(2026, 10, 22, 15, 4));
    expect(label.startsWith('Checkpoint ')).toBe(true);
    expect(label.length).toBeGreaterThan('Checkpoint '.length);
  });
});
