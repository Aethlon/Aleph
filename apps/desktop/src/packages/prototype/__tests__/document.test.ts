import { describe, expect, it } from 'vitest';
import {
  addComment,
  addFrame,
  bringFramesToFront,
  createCanvasDocument,
  duplicateFrames,
  makeFrame,
  removeComment,
  removeFrames,
  sendFramesToBack,
  updateComment,
  updateFrame,
} from '../model/document';
import { MAX_COMMENTS, MAX_FRAMES, type CanvasComment } from '../model/types';

function comment(id: string, text = 'note'): CanvasComment {
  return { id, x: 0, y: 0, text, frameId: null, createdAt: 1, updatedAt: 1 };
}

describe('prototype canvas document', () => {
  it('adds frames in paint order and assigns z', () => {
    const doc = createCanvasDocument();
    const next = addFrame(
      addFrame(doc, makeFrame({ id: 'a', at: { x: 0, y: 0 } })),
      makeFrame({ id: 'b', at: { x: 40, y: 40 } }),
    );
    expect(next.frames.map((frame) => frame.id)).toEqual(['a', 'b']);
    expect(next.frames.map((frame) => frame.z)).toEqual([0, 1]);
  });

  it('caps frames at the limit', () => {
    let doc = createCanvasDocument();
    for (let index = 0; index < MAX_FRAMES + 5; index += 1) {
      doc = addFrame(doc, makeFrame({ id: `f${index}`, at: { x: index, y: 0 } }));
    }
    expect(doc.frames).toHaveLength(MAX_FRAMES);

    const duplicate = duplicateFrames(doc, [doc.frames[0].id]);
    expect(duplicate.frames).toHaveLength(MAX_FRAMES);
  });

  it('duplicates a frame as a similar copy with the same component', () => {
    const doc = addFrame(
      createCanvasDocument(),
      makeFrame({ id: 'a', at: { x: 10, y: 10 }, componentId: 'hero', title: 'Hero' }),
    );
    const next = duplicateFrames(doc, ['a']);
    expect(next.frames).toHaveLength(2);
    expect(next.frames[1]).toMatchObject({ componentId: 'hero', x: 34, y: 34 });
    expect(next.frames[1].title).toContain('copy');
    expect(next.frames[1].id).not.toBe('a');
  });

  it('reorders z and keeps z equal to the array index', () => {
    let doc = createCanvasDocument();
    for (const id of ['a', 'b', 'c']) {
      doc = addFrame(doc, makeFrame({ id, at: { x: 0, y: 0 } }));
    }
    const front = bringFramesToFront(doc, ['a']);
    expect(front.frames.map((frame) => frame.id)).toEqual(['b', 'c', 'a']);
    expect(front.frames.map((frame) => frame.z)).toEqual([0, 1, 2]);

    const back = sendFramesToBack(front, ['a']);
    expect(back.frames.map((frame) => frame.id)).toEqual(['a', 'b', 'c']);
  });

  it('updates a frame rect through the same clamps', () => {
    const doc = addFrame(createCanvasDocument(), makeFrame({ id: 'a', at: { x: 0, y: 0 } }));
    const next = updateFrame(doc, 'a', { x: 120, y: 80, width: 10, height: 10 });
    expect(next.frames[0]).toMatchObject({ x: 120, y: 80 });
    expect(next.frames[0].width).toBeGreaterThanOrEqual(220);
    expect(next.frames[0].height).toBeGreaterThanOrEqual(180);
  });

  it('removes frames and detaches their comments', () => {
    let doc = addFrame(createCanvasDocument(), makeFrame({ id: 'a', at: { x: 0, y: 0 } }));
    doc = addComment(doc, { ...comment('c1'), frameId: 'a' });
    const next = removeFrames(doc, ['a']);
    expect(next.frames).toHaveLength(0);
    expect(next.comments[0].frameId).toBeNull();
  });

  it('adds, edits and deletes comments with a hard cap', () => {
    let doc = createCanvasDocument();
    doc = addComment(doc, comment('c1', 'first'));
    expect(doc.comments[0].text).toBe('first');
    doc = updateComment(doc, 'c1', { text: 'edited' });
    expect(doc.comments[0].text).toBe('edited');
    doc = removeComment(doc, 'c1');
    expect(doc.comments).toHaveLength(0);

    for (let index = 0; index < MAX_COMMENTS + 5; index += 1) {
      doc = addComment(doc, comment(`c${index}`));
    }
    expect(doc.comments).toHaveLength(MAX_COMMENTS);
  });
});
