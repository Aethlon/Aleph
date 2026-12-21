import { describe, expect, it } from 'vitest';
import {
  elementBounds,
  elementsFrom,
  measureText,
  parseDiagramJson,
  parseScene,
  sceneBounds,
  seedFor,
} from '../scene';

describe('excalidraw scene parsing', () => {
  it('parses a scene string with trailing commas and surrounding prose', () => {
    const raw = `Here is the drawing:
      {
        "type": "excalidraw",
        "elements": [
          { "id": "a", "type": "rectangle", "x": 10, "y": 20, "width": 120, "height": 60, },
          { "id": "b", "type": "text", "x": 14, "y": 30, "width": 0, "height": 0, "text": "Hello", "fontSize": 16 },
        ],
      }`;
    const scene = parseScene(raw);
    expect(scene?.elements.map((element) => element.id)).toEqual(['a', 'b']);
    expect(scene?.elements[0]).toMatchObject({ x: 10, y: 20, width: 120, height: 60 });
  });

  it('accepts a bare elements array and drops deleted, duplicate and invalid rows', () => {
    const elements = elementsFrom([
      { id: 'a', type: 'rectangle', x: 0, y: 0, width: 10, height: 10 },
      { id: 'a', type: 'rectangle', x: 9, y: 9, width: 10, height: 10 },
      { id: 'gone', type: 'ellipse', isDeleted: true },
      { type: 'rectangle', x: 1, y: 1 },
      'nope',
    ]);
    expect(elements).toHaveLength(1);
    expect(elements[0].x).toBe(0);
  });

  it('returns null when there is nothing to draw', () => {
    expect(parseScene('not json')).toBeNull();
    expect(parseScene({ elements: [] })).toBeNull();
    expect(parseScene(null)).toBeNull();
  });

  it('unwraps a nested scene field', () => {
    const scene = parseScene({ scene: { elements: [{ id: 'x', type: 'diamond', x: 0, y: 0, width: 5, height: 5 }] } });
    expect(scene?.elements[0].type).toBe('diamond');
  });

  it('measures an arrow from its point offsets, including negative ones', () => {
    const bounds = elementBounds({
      id: 'e',
      type: 'arrow',
      x: 100,
      y: 100,
      width: 0,
      height: 0,
      points: [[0, 0], [40, 0], [40, -30], [-10, -30]],
    });
    expect(bounds).toEqual({ x: 90, y: 70, width: 50, height: 30 });
  });

  it('unions scene bounds and estimates text width by glyph', () => {
    const elements = elementsFrom([
      { id: 'a', type: 'rectangle', x: 0, y: 0, width: 100, height: 40 },
      { id: 't', type: 'text', x: 10, y: 10, text: 'wide words here', fontSize: 20 },
    ]);
    const bounds = sceneBounds(elements);
    expect(bounds?.x).toBe(0);
    expect(bounds?.height).toBeGreaterThanOrEqual(40);
    expect(measureText('mmmm', 10)).toBeGreaterThan(measureText('iiii', 10));
    expect(seedFor('same-id')).toBe(seedFor('same-id'));
    expect(seedFor('same-id')).not.toBe(seedFor('other-id'));
  });

  it('tolerates a JSON payload wrapped in text', () => {
    expect(parseDiagramJson('prefix {"a": 1,} suffix')).toEqual({ a: 1 });
  });
});
