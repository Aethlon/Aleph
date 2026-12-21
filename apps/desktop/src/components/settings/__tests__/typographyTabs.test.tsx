/**
 * The two tabs that own text size and window zoom.
 *
 * Both had the same defect shape: a real store field behind a control that did
 * not reach the thing it claims to control (text size never touched a component
 * that scaled, zoom never touched the DOM). These tests assert the DOM and the
 * persisted store, not that the row re-rendered.
 *
 * Store writes happen BEFORE `render` on purpose: a `useStore.setState` after
 * mount is an out-of-band React update, so reading the DOM in the same tick
 * would test the scheduler rather than the setting.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';

const { invokeMock, emitToAgentMock } = vi.hoisted(() => ({
  invokeMock: vi.fn().mockResolvedValue(undefined),
  emitToAgentMock: vi.fn().mockResolvedValue(true),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('../../../lib/windowAgent', () => ({
  XW_EVENTS: { themeChanged: 'haru-xw:theme-changed' },
  emitToAgentWindow: emitToAgentMock,
}));

import { useStore } from '../../../store';
import { APP_FONT_SIZE_MIN, APP_FONT_SIZE_MAX, TERMINAL_FONT_SIZE_MIN } from '../../../store/uiStore';
import AppearanceTab from '../tabs/AppearanceTab';
import GeneralTab from '../tabs/GeneralTab';

beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute('style');
  cleanup();
});

describe('Appearance ? app text size', () => {
  it('shows the stored value, and refuses a size outside the range', () => {
    useStore.setState({ appFontSize: 22 });
    render(<AppearanceTab />);
    expect((screen.getByLabelText('App text size value') as HTMLInputElement).value).toBe('22');

    const typed = screen.getByLabelText('App text size value') as HTMLInputElement;
    fireEvent.change(typed, { target: { value: '4' } });
    fireEvent.blur(typed);
    expect(useStore.getState().appFontSize).toBe(APP_FONT_SIZE_MIN);
    expect(document.documentElement.style.getPropertyValue('--font-size-base')).toBe(
      `${APP_FONT_SIZE_MIN}px`,
    );

    fireEvent.change(typed, { target: { value: '99' } });
    fireEvent.blur(typed);
    expect(useStore.getState().appFontSize).toBe(APP_FONT_SIZE_MAX);
  });

  it('the slider cannot offer a size outside the range', () => {
    render(<AppearanceTab />);
    const slider = screen.getByLabelText('App text size') as HTMLInputElement;
    expect(Number(slider.min)).toBe(APP_FONT_SIZE_MIN);
    expect(Number(slider.max)).toBe(APP_FONT_SIZE_MAX);
    // Every preset is inside the range too - a preset that clamps silently is a
    // button that lies about what it set.
    const text = document.body.textContent ?? '';
    for (const label of ['Small', 'Default', 'Comfortable', 'Large']) {
      expect(text, label).toContain(`${label} (`);
    }
    expect(text).toContain('Small (13px)');
    expect(text).toContain('Large (19px)');
  });
});

describe('Appearance ? theme surface', () => {
  it('groups mode and both palettes under one heading with searchable pickers', () => {
    render(<AppearanceTab />);
    expect(screen.getByRole('heading', { name: 'Theme' })).toBeInTheDocument();
    expect(screen.getByText('Mode')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Dark theme:/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Light theme:/ })).toBeInTheDocument();
  });
});

describe('Appearance ? terminal font size', () => {
  it('reads and writes the field the terminal actually uses', () => {
    useStore.getState().setTerminalSettings({ font_size: 17 });
    render(<AppearanceTab />);
    // terminalSettings.font_size is what features/terminal reads; the old
    // control wrote a separate field nothing consumed.
    const typed = screen.getByLabelText('Terminal font size value') as HTMLInputElement;
    expect(typed.value).toBe('17');

    fireEvent.change(typed, { target: { value: '3' } });
    fireEvent.blur(typed);
    expect(useStore.getState().terminalSettings.font_size).toBe(TERMINAL_FONT_SIZE_MIN);

    const again = screen.getByLabelText('Terminal font size value') as HTMLInputElement;
    fireEvent.change(again, { target: { value: '21' } });
    fireEvent.blur(again);
    expect(useStore.getState().terminalSettings.font_size).toBe(21);
  });
});

describe('General ? window zoom', () => {
  it('shows the stored zoom and applies it to the document', () => {
    render(<GeneralTab />);
    const typed = screen.getByLabelText('App zoom value') as HTMLInputElement;
    expect(typed.value).toBe('100');

    fireEvent.change(typed, { target: { value: '125' } });
    fireEvent.blur(typed);
    expect(useStore.getState().appZoom).toBe(1.25);
    expect(document.documentElement.style.zoom).toBe('1.25');
  });

  it('resets to 100% from the visible button', () => {
    render(<GeneralTab />);
    fireEvent.change(screen.getByLabelText('App zoom'), { target: { value: '1.6' } });
    fireEvent.click(screen.getByText('Reset zoom'));
    expect(useStore.getState().appZoom).toBe(1);
    expect((screen.getByLabelText('App zoom value') as HTMLInputElement).value).toBe('100');
  });

  it('lists the binding that is actually bound, from the persisted config', () => {
    useStore.setState({
      shortcuts: { ...useStore.getState().shortcuts, commandPalette: 'ctrl+alt+k' },
    });
    render(<GeneralTab />);
    // Ctrl+Shift+P used to be documented as "toggle chat panel" while it is the
    // command palette, so the label has to follow the key.
    const row = screen.getByText('Open the command palette').closest('div');
    expect(row?.textContent).toContain('Ctrl Alt K');
  });
});
