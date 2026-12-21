// The terminal strip's layout invariants, asserted against the stylesheet.
//
// The failures this pins were visible, not theoretical: at 420px the tab strip
// collapsed to 0px because the context label could not shrink, and a secondary
// split pane's xterm rendered taller than its host because xterm has no height
// of its own.
import { describe, it, expect } from 'vitest';
import css from '../terminal.css?raw';

const block = (selector: string): string => {
  const at = css.indexOf(`${selector} {`);
  expect(at, `${selector} exists`).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf('}', at));
};

describe('terminal strip layout CSS', () => {
  it('makes the tab strip the flexible element and never collapses it', () => {
    const strip = block('.terminal-tabstrip');
    expect(strip).toMatch(/flex:\s*1 1 auto/);
    expect(strip).toMatch(/min-width:\s*88px/);
  });

  it('lets the context label yield before the tabs', () => {
    const context = block('.terminal-bar-context');
    expect(context).toMatch(/flex:\s*0 1 auto/);
    expect(context).toMatch(/min-width:\s*0/);
  });

  it('hides the secondary context in the narrow container, keeping tabs and actions', () => {
    expect(css).toMatch(/@container terminal-panel \(max-width: 700px\)[\s\S]*?\.terminal-bar-context\s*\{\s*display:\s*none;/);
    expect(css).toMatch(/@container terminal-panel \(max-width: 520px\)[\s\S]*?\.terminal-bar-optional\s*\{\s*display:\s*none;/);
  });

  it('sizes xterm from the instance root so split panes cannot overflow', () => {
    const rule = block('.terminal-instance .xterm');
    expect(rule).toMatch(/height:\s*100%/);
  });

  it('keeps the toolbar compact', () => {
    expect(block('.terminal-bar')).toMatch(/height:\s*30px/);
  });

  it('does not put raw colour values in the terminal chrome', () => {
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b/i);
    expect(css).not.toMatch(/\brgba?\(/i);
  });
});
