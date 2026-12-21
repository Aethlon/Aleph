import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Select } from '../Select';

beforeAll(() => {
  // jsdom does not implement the pointer-capture and scroll APIs Radix uses
  // to position and focus a select popup. These are no-op shims, not behaviour
  // under test.
  if (!Element.prototype.hasPointerCapture) {
    Element.prototype.hasPointerCapture = () => false;
  }
  if (!Element.prototype.setPointerCapture) {
    Element.prototype.setPointerCapture = () => {};
  }
  if (!Element.prototype.releasePointerCapture) {
    Element.prototype.releasePointerCapture = () => {};
  }
  if (!Element.prototype.scrollIntoView) {
    Element.prototype.scrollIntoView = () => {};
  }
  if (!globalThis.ResizeObserver) {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
});

const OPTIONS = [
  { value: 'one', label: 'One' },
  { value: 'two', label: 'Two' },
  { value: 'three', label: 'Three' },
];

afterEach(() => cleanup());

describe('Select', () => {
  it('opens the listbox and chooses an option', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<Select ariaLabel="Test choice" options={OPTIONS} value="one" onChange={onChange} />);

    await user.click(screen.getByRole('combobox', { name: 'Test choice' }));
    expect(await screen.findByRole('listbox')).toBeInTheDocument();
    await user.click(screen.getByRole('option', { name: 'Two' }));
    expect(onChange).toHaveBeenCalledWith('two');
    expect(screen.queryByRole('listbox')).toBeNull();
  });

  it('moves with the keyboard and closes on Escape without leaking it', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const onWindowKey = vi.fn();
    window.addEventListener('keydown', onWindowKey);
    render(<Select ariaLabel="Test choice" options={OPTIONS} value="one" onChange={onChange} />);

    const trigger = screen.getByRole('combobox', { name: 'Test choice' });
    trigger.focus();
    await user.keyboard('{ArrowDown}');
    expect(await screen.findByRole('listbox')).toBeInTheDocument();
    await user.keyboard('{ArrowDown}{Enter}');
    expect(onChange).toHaveBeenCalledWith('two');

    await user.click(trigger);
    expect(await screen.findByRole('listbox')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('listbox')).toBeNull();
    expect(document.activeElement).toBe(trigger);
    const escapeLeaked = onWindowKey.mock.calls.some(
      (call) => (call[0] as KeyboardEvent).key === 'Escape',
    );
    expect(escapeLeaked).toBe(false);
    window.removeEventListener('keydown', onWindowKey);
  });

  it('renders a custom option and value', async () => {
    const user = userEvent.setup();
    render(
      <Select
        ariaLabel="Swatch choice"
        options={OPTIONS}
        value="one"
        renderValue={(option) => <span>value: {option?.label}</span>}
        renderOption={(option) => <span>option: {option.label}</span>}
      />,
    );
    expect(screen.getByText('value: One')).toBeInTheDocument();
    await user.click(screen.getByRole('combobox', { name: 'Swatch choice' }));
    expect(await screen.findByText('option: Two')).toBeInTheDocument();
  });

  it('stays controlled when the selected value resolves after mount', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const { rerender } = render(
      <Select ariaLabel="Late value" options={OPTIONS} value={undefined} onChange={() => {}} />,
    );
    rerender(<Select ariaLabel="Late value" options={OPTIONS} value="two" onChange={() => {}} />);
    expect(screen.getByRole('combobox', { name: 'Late value' })).toHaveTextContent('Two');
    const messages = warn.mock.calls.flat().map((entry) => String(entry)).join(' ');
    expect(messages).not.toContain('uncontrolled to controlled');
    warn.mockRestore();
  });
});
