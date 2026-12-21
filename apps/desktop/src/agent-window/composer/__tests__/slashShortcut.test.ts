import { describe, expect, it } from 'vitest';
import {
  hasBlockingSurface,
  isEditableTarget,
  shouldFocusComposerForSlash,
  slashShortcutIntent,
  type SlashKeyEventLike,
} from '../slashShortcut';

function slashEvent(overrides: Partial<SlashKeyEventLike> = {}): SlashKeyEventLike {
  return {
    key: '/',
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    defaultPrevented: false,
    target: document.body,
    ...overrides,
  };
}

describe('isEditableTarget', () => {
  it('recognises text entry and contenteditable hosts', () => {
    const input = document.createElement('input');
    const textarea = document.createElement('textarea');
    const editor = document.createElement('div');
    editor.setAttribute('contenteditable', 'true');
    const button = document.createElement('button');
    expect(isEditableTarget(input)).toBe(true);
    expect(isEditableTarget(textarea)).toBe(true);
    expect(isEditableTarget(editor)).toBe(true);
    expect(isEditableTarget(button)).toBe(false);
    expect(isEditableTarget(null)).toBe(false);
  });
});

describe('hasBlockingSurface', () => {
  it('sees open dialogs, menus and listboxes', () => {
    expect(hasBlockingSurface(document)).toBe(false);
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.append(dialog);
    expect(hasBlockingSurface(document)).toBe(true);
    dialog.remove();
  });
});

describe('shouldFocusComposerForSlash', () => {
  it('accepts a plain slash outside any text field', () => {
    expect(shouldFocusComposerForSlash(slashEvent(), document)).toBe(true);
  });

  it('preserves literal slashes while typing', () => {
    const textarea = document.createElement('textarea');
    expect(shouldFocusComposerForSlash(slashEvent({ target: textarea }), document)).toBe(false);
  });

  it('ignores modifiers, other keys and handled events', () => {
    expect(shouldFocusComposerForSlash(slashEvent({ ctrlKey: true }), document)).toBe(false);
    expect(shouldFocusComposerForSlash(slashEvent({ metaKey: true }), document)).toBe(false);
    expect(shouldFocusComposerForSlash(slashEvent({ altKey: true }), document)).toBe(false);
    expect(shouldFocusComposerForSlash(slashEvent({ key: '?' }), document)).toBe(false);
    expect(shouldFocusComposerForSlash(slashEvent({ defaultPrevented: true }), document)).toBe(false);
  });

  it('does not steal the key from an open menu or dialog', () => {
    const menu = document.createElement('div');
    menu.setAttribute('role', 'menu');
    document.body.append(menu);
    expect(shouldFocusComposerForSlash(slashEvent(), document)).toBe(false);
    menu.remove();
  });
});

describe('slashShortcutIntent', () => {
  it('starts a slash command for an empty draft', () => {
    expect(slashShortcutIntent('')).toEqual({ value: '/', query: '', caret: 1 });
    expect(slashShortcutIntent('   ')).toEqual({ value: '/', query: '', caret: 1 });
  });

  it('reopens the list for a parked slash token', () => {
    expect(slashShortcutIntent('/')).toEqual({ value: '/', query: '', caret: 1 });
    expect(slashShortcutIntent('/go')).toEqual({ value: '/go', query: 'go', caret: 3 });
    expect(slashShortcutIntent('/skill:review')).toEqual({
      value: '/skill:review',
      query: 'skill:review',
      caret: 13,
    });
  });

  it('never rewrites a real draft', () => {
    expect(slashShortcutIntent('/goal add a test')).toEqual({
      value: '/goal add a test',
      query: null,
      caret: 16,
    });
    expect(slashShortcutIntent('explain the loop')).toEqual({
      value: 'explain the loop',
      query: null,
      caret: 16,
    });
  });
});
