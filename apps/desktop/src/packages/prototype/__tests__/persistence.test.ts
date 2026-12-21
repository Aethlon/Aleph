import { describe, expect, it } from 'vitest';
import {
  canvasStorageKey,
  migrateCanvasDocument,
  readCanvasDocument,
  writeCanvasDocument,
  type CanvasStorage,
} from '../model/persistence';
import { MAX_COMMENTS, MAX_FRAMES, type CanvasDocument } from '../model/types';

function memoryStorage(): CanvasStorage & { data: Map<string, string> } {
  const data = new Map<string, string>();
  return {
    data,
    getItem: (key) => data.get(key) ?? null,
    setItem: (key, value) => {
      data.set(key, value);
    },
  };
}

const DOC: CanvasDocument = {
  viewport: { x: 10, y: -20, zoom: 1.5 },
  frames: [
    {
      id: 'frame-1',
      title: 'Hero',
      componentId: 'hero-card',
      x: 12,
      y: 24,
      width: 420,
      height: 360,
      z: 0,
    },
  ],
  comments: [
    {
      id: 'comment-1',
      x: 30,
      y: 40,
      text: 'make the CTA bigger',
      frameId: 'frame-1',
      createdAt: 1,
      updatedAt: 2,
    },
  ],
};

describe('prototype canvas persistence', () => {
  it('round-trips one document under the versioned per-project key', () => {
    const storage = memoryStorage();
    writeCanvasDocument('C:/work/app', DOC, storage);
    expect(canvasStorageKey('C:/work/app')).toBe('haru:prototype:canvas:v1:C:/work/app');
    expect(storage.data.has(canvasStorageKey('C:/work/app'))).toBe(true);
    expect(readCanvasDocument('C:/work/app', storage)).toEqual(DOC);
  });

  it('clamps malformed geometry, zoom and text instead of trusting the blob', () => {
    const doc = migrateCanvasDocument({
      version: 1,
      viewport: { x: 'nope', y: 2, zoom: 99 },
      frames: [
        {
          id: 'frame-1',
          componentId: 42,
          x: 1e12,
          y: -1e12,
          width: -20,
          height: 1e9,
          z: 'nope',
        },
      ],
      comments: [{ id: 'c1', x: 0, y: 0, text: 'x'.repeat(5000) }],
    });
    expect(doc).not.toBeNull();
    expect(doc?.viewport).toEqual({ x: 0, y: 2, zoom: 3 });
    expect(doc?.frames[0].x).toBe(1_000_000);
    expect(doc?.frames[0].y).toBe(-1_000_000);
    expect(doc?.frames[0].width).toBeGreaterThanOrEqual(220);
    expect(doc?.frames[0].height).toBeLessThanOrEqual(4096);
    expect(doc?.frames[0].componentId).toBeNull();
    expect(doc?.frames[0].z).toBe(0);
    expect(doc?.comments[0].text).toHaveLength(2000);
  });

  it('ignores future versions, non-objects and unreadable storage', () => {
    expect(migrateCanvasDocument({ version: 7, frames: [] })).toBeNull();
    expect(migrateCanvasDocument('not a document')).toBeNull();
    expect(migrateCanvasDocument(null)).toBeNull();

    const storage = memoryStorage();
    storage.data.set(canvasStorageKey('p'), '{broken json');
    expect(readCanvasDocument('p', storage)).toBeNull();
  });

  it('migrates v0 artboards and legacy field names', () => {
    const doc = migrateCanvasDocument({
      version: 0,
      viewport: { x: 1, y: 2, zoom: 1 },
      artboards: [
        { id: 'old-board', label: 'Old board', component: 'card', x: 10, y: 20, width: 300, height: 400 },
      ],
      comments: [],
    });
    expect(doc?.frames[0]).toMatchObject({
      id: 'old-board',
      title: 'Old board',
      componentId: 'card',
      x: 10,
      y: 20,
      z: 0,
    });
    expect(doc?.viewport).toEqual({ x: 1, y: 2, zoom: 1 });
  });

  it('caps frames and comments and normalizes z to paint order', () => {
    const doc = migrateCanvasDocument({
      version: 1,
      frames: Array.from({ length: MAX_FRAMES + 20 }, (_, index) => ({
        id: `frame-${index}`,
        x: index,
        y: index,
        width: 300,
        height: 300,
        z: MAX_FRAMES - index,
      })),
      comments: Array.from({ length: MAX_COMMENTS + 20 }, (_, index) => ({
        id: `comment-${index}`,
        text: `note ${index}`,
      })),
    });
    expect(doc?.frames).toHaveLength(MAX_FRAMES);
    expect(doc?.comments).toHaveLength(MAX_COMMENTS);
    expect(doc?.frames.map((frame) => frame.z)).toEqual(doc?.frames.map((_, index) => index));
  });

  it('drops duplicate ids and survives storage that throws', () => {
    const doc = migrateCanvasDocument({
      version: 1,
      frames: [
        { id: 'same', x: 0, y: 0 },
        { id: 'same', x: 5, y: 5 },
      ],
    });
    expect(doc?.frames).toHaveLength(1);

    const broken: CanvasStorage = {
      getItem: () => {
        throw new Error('private mode');
      },
      setItem: () => {
        throw new Error('quota');
      },
    };
    expect(readCanvasDocument('p', broken)).toBeNull();
    expect(() => writeCanvasDocument('p', DOC, broken)).not.toThrow();
  });
});
