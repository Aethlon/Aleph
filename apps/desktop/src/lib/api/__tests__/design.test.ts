/// <reference types="vite/client" />
import { describe, expect, it } from 'vitest';
import pickerScript from '../../../agent-window/review/designPicker.js?raw';
import { normalizePreviewUrl } from '../design';

describe('normalizePreviewUrl', () => {
  it('keeps an explicit http(s) URL', () => {
    expect(normalizePreviewUrl('http://localhost:5173')).toBe('http://localhost:5173');
    expect(normalizePreviewUrl('https://localhost:3000/app')).toBe('https://localhost:3000/app');
  });

  it('adds http to a bare host and port', () => {
    expect(normalizePreviewUrl('localhost:3000')).toBe('http://localhost:3000');
    expect(normalizePreviewUrl('127.0.0.1:8080')).toBe('http://127.0.0.1:8080');
  });

  it('falls back to the default dev URL when empty', () => {
    expect(normalizePreviewUrl('   ')).toBe('http://localhost:3000');
  });
});

describe('design picker script', () => {
  it('captures the selector, computed styles and markup of a clicked element', () => {
    // The picker is injected by Rust; run the exact string in jsdom so the
    // contract is tested without needing the desktop webview.
    const run = new Function(pickerScript);
    run();

    const button = document.createElement('button');
    button.id = 'save-button';
    button.className = 'primary action';
    button.textContent = 'Save';
    document.body.appendChild(button);

    button.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));

    const picked = (
      window as unknown as {
        __HARU_DESIGN_PICK__: {
          seq: number;
          selector: string;
          tag: string;
          css: string;
          markup: string;
          text: string;
          styles: Record<string, string>;
        } | null;
      }
    ).__HARU_DESIGN_PICK__;
    expect(picked).not.toBeNull();
    expect(picked?.selector).toBe('#save-button');
    expect(picked?.tag).toBe('button');
    expect(picked?.text).toBe('Save');
    expect(picked?.css).toContain('#save-button {');
    expect(picked?.css).toContain('display:');
    expect(picked?.markup).toContain('id="save-button"');
    expect(picked?.styles).toHaveProperty('font-size');

    button.remove();
    document.getElementById('__haru_design_overlay__')?.remove();
    delete (window as unknown as Record<string, unknown>).__HARU_DESIGN_PICK__;
    delete (window as unknown as Record<string, unknown>).__HARU_DESIGN_INSTALLED__;
  });
});

