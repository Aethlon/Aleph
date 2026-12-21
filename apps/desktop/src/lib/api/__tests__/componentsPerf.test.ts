import { beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * The catalogue and file reads are the two backend calls every Prototype/Canvas
 * mount repeats. These tests pin the sharing contract: one in-flight invoke per
 * key, one cached result per key, and an event that invalidates exactly what it
 * changed.
 */

const transport = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock('../../transport', () => ({ invoke: transport.invoke }));

import {
  componentList,
  componentRead,
  resetComponentApiCaches,
  type Component,
  type ComponentInfo,
} from '../components';
import { globalEventBus } from '../../agent/stream/event-bus';

const info = (id: string): ComponentInfo => ({
  id,
  name: id.toUpperCase(),
  description: '',
  updated_at: 1,
  file_count: 1,
});

const component = (id: string): Component => ({
  info: info(id),
  files: [{ path: `${id}.tsx`, content: `export function ${id}() { return <div />; }` }],
});

describe('component API sharing', () => {
  beforeEach(() => {
    transport.invoke.mockReset();
    globalEventBus.clear();
    resetComponentApiCaches();
  });

  it('shares one catalogue invoke between concurrent readers and reuses it', async () => {
    const list = [info('a'), info('b')];
    transport.invoke.mockResolvedValue(list);

    const [first, second] = await Promise.all([
      componentList('C:/project'),
      componentList('C:/project'),
    ]);
    expect(transport.invoke).toHaveBeenCalledTimes(1);
    expect(first).toBe(list);
    expect(second).toBe(list);

    await componentList('C:/project');
    expect(transport.invoke).toHaveBeenCalledTimes(1);
  });

  it('re-reads the catalogue after a component event', async () => {
    transport.invoke.mockResolvedValue([info('a')]);
    await componentList('C:/project');
    expect(transport.invoke).toHaveBeenCalledTimes(1);

    globalEventBus.emit('component.saved', { id: 'a' });
    await componentList('C:/project');
    expect(transport.invoke).toHaveBeenCalledTimes(2);
  });

  it('shares one file read and invalidates only the saved component', async () => {
    transport.invoke.mockImplementation(async (_cmd: string, args: { id: string }) =>
      component(args.id),
    );

    const [first, second] = await Promise.all([
      componentRead('C:/project', 'a'),
      componentRead('C:/project', 'a'),
    ]);
    expect(transport.invoke).toHaveBeenCalledTimes(1);
    expect(first).toBe(second);

    globalEventBus.emit('component.saved', { id: 'b' });
    await componentRead('C:/project', 'a');
    expect(transport.invoke).toHaveBeenCalledTimes(1);

    globalEventBus.emit('component.saved', { id: 'a' });
    await componentRead('C:/project', 'a');
    expect(transport.invoke).toHaveBeenCalledTimes(2);
  });
});
