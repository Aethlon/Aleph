import { renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { globalEventBus } from '../../stream/event-bus';
import { useConversations } from '../../../../agent-window/conversations/useConversations';

/**
 * Both hosted surfaces stay mounted and both call `useConversations`, so the
 * rail-event subscription must be shared, not registered once per surface.
 */
describe('useConversations rail subscription', () => {
  beforeEach(() => globalEventBus.clear());
  afterEach(() => globalEventBus.clear());

  it('keeps one listener set while any surface is mounted', () => {
    const first = renderHook(() => useConversations());
    expect(globalEventBus.listenerCount('session.finish')).toBe(1);

    const second = renderHook(() => useConversations());
    expect(globalEventBus.listenerCount('session.finish')).toBe(1);

    first.unmount();
    expect(globalEventBus.listenerCount('session.finish')).toBe(1);

    second.unmount();
    expect(globalEventBus.listenerCount('session.finish')).toBe(0);
  });
});
