import * as React from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Progress } from '../primitives/progress';
import { Tabs } from '../primitives/Tabs';
import { Input } from '../primitives/Input';
import { RadioGroup } from '../primitives/RadioGroup';
import { Drawer } from '../primitives/Drawer';
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '../primitives/collapsible';
import { Combobox } from '../primitives/Combobox';

afterEach(() => cleanup());

describe('Progress', () => {
  it('is a labelled progressbar with clamped values', () => {
    const { rerender } = render(<Progress value={42} aria-label="Indexing" />);
    const bar = screen.getByRole('progressbar', { name: 'Indexing' });
    expect(bar).toHaveAttribute('aria-valuemin', '0');
    expect(bar).toHaveAttribute('aria-valuemax', '100');
    expect(bar).toHaveAttribute('aria-valuenow', '42');

    rerender(<Progress value={180} aria-label="Indexing" />);
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '100');

    rerender(<Progress value={-20} aria-label="Indexing" />);
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '0');
  });
});

describe('Tabs', () => {
  const tabs = [
    { id: 'alpha', label: 'Alpha' },
    { id: 'beta', label: 'Beta' },
  ];

  it('exposes a tablist with a selected, roving tab stop', () => {
    render(<Tabs ariaLabel="Views" tabs={tabs} activeTab="alpha" onChange={() => {}} />);
    expect(screen.getByRole('tablist', { name: 'Views' })).toBeInTheDocument();
    const alpha = screen.getByRole('tab', { name: 'Alpha' });
    const beta = screen.getByRole('tab', { name: 'Beta' });
    expect(alpha).toHaveAttribute('aria-selected', 'true');
    expect(alpha).toHaveAttribute('tabindex', '0');
    expect(beta).toHaveAttribute('aria-selected', 'false');
    expect(beta).toHaveAttribute('tabindex', '-1');
  });

  it('moves with arrow keys and activates the next tab', () => {
    const onChange = vi.fn();
    render(<Tabs tabs={tabs} activeTab="alpha" onChange={onChange} />);
    const alpha = screen.getByRole('tab', { name: 'Alpha' });
    alpha.focus();
    fireEvent.keyDown(alpha, { key: 'ArrowRight' });
    expect(onChange).toHaveBeenCalledWith('beta');
    expect(screen.getByRole('tab', { name: 'Beta' })).toHaveFocus();

    fireEvent.keyDown(screen.getByRole('tab', { name: 'Beta' }), { key: 'ArrowRight' });
    expect(onChange).toHaveBeenLastCalledWith('alpha');
    fireEvent.keyDown(screen.getByRole('tab', { name: 'Alpha' }), { key: 'End' });
    expect(onChange).toHaveBeenLastCalledWith('beta');
  });
});

describe('Input', () => {
  it('associates its error message with the field', () => {
    render(<Input label="Email" error="Email is required" />);
    const input = screen.getByLabelText('Email');
    const error = screen.getByRole('alert');
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(input).toHaveAttribute('aria-describedby', error.id);
    expect(error).toHaveTextContent('Email is required');
  });

  it('keeps a caller supplied description alongside the error', () => {
    render(<Input label="Name" error="Too short" aria-describedby="name-hint" />);
    const ids = screen.getByLabelText('Name').getAttribute('aria-describedby')?.split(' ') ?? [];
    expect(ids).toContain('name-hint');
    expect(ids).toContain(screen.getByRole('alert').id);
  });
});

describe('RadioGroup', () => {
  const options = [
    { value: 'one', label: 'One', description: 'The first' },
    { value: 'two', label: 'Two' },
  ];

  it('moves the dot when uncontrolled', () => {
    render(<RadioGroup label="Pick one" options={options} />);
    const one = screen.getByRole('radio', { name: 'One' });
    const two = screen.getByRole('radio', { name: 'Two' });
    fireEvent.click(one);
    expect(one).toBeChecked();
    fireEvent.click(two);
    expect(two).toBeChecked();
    expect(one).not.toBeChecked();
  });

  it('stays controlled and reports the choice', () => {
    const onValueChange = vi.fn();
    render(<RadioGroup options={options} value="one" onValueChange={onValueChange} />);
    const one = screen.getByRole('radio', { name: 'One' });
    fireEvent.click(screen.getByRole('radio', { name: 'Two' }));
    expect(onValueChange).toHaveBeenCalledWith('two');
    expect(one).toBeChecked();
  });

  it('describes an option from its description', () => {
    render(<RadioGroup options={options} />);
    expect(screen.getByRole('radio', { name: 'One' }).getAttribute('aria-describedby')).toBeTruthy();
  });
});

describe('Drawer', () => {
  function Harness() {
    const [open, setOpen] = React.useState(false);
    return (
      <>
        <button type="button" onClick={() => setOpen(true)}>
          Open drawer
        </button>
        <Drawer open={open} onClose={() => setOpen(false)} title="Details">
          <button type="button">Inside</button>
        </Drawer>
      </>
    );
  }

  it('moves focus in, traps Tab, closes on Escape and restores focus', async () => {
    const user = userEvent.setup();
    render(<Harness />);
    const opener = screen.getByRole('button', { name: 'Open drawer' });
    await user.click(opener);

    const dialog = screen.getByRole('dialog', { name: 'Details' });
    expect(dialog).toBeInTheDocument();
    const close = screen.getByRole('button', { name: 'Close' });
    const inside = screen.getByRole('button', { name: 'Inside' });
    await waitFor(() => expect(close).toHaveFocus());

    inside.focus();
    await user.tab();
    expect(close).toHaveFocus();
    await user.tab({ shift: true });
    expect(inside).toHaveFocus();

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).toBeNull();
    await waitFor(() => expect(opener).toHaveFocus());
  });
});

describe('Collapsible', () => {
  it('wires the trigger to the content it discloses', () => {
    render(
      <Collapsible>
        <CollapsibleTrigger>Toggle</CollapsibleTrigger>
        <CollapsibleContent>Body</CollapsibleContent>
      </Collapsible>,
    );
    const trigger = screen.getByRole('button', { name: 'Toggle' });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Body')).toBeNull();
    fireEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    const content = screen.getByText('Body');
    expect(trigger).toHaveAttribute('aria-controls', content.id);
  });
});

describe('Combobox', () => {
  it('keeps the active option inside the filtered window', () => {
    render(
      <Combobox
        options={[
          { value: 'ts', label: 'TypeScript' },
          { value: 'rs', label: 'Rust' },
        ]}
      />,
    );
    const input = screen.getByRole('combobox');
    expect(input).not.toHaveAttribute('aria-controls');
    fireEvent.focus(input);
    expect(input).toHaveAttribute('aria-controls');

    fireEvent.change(input, { target: { value: 'zzz' } });
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.change(input, { target: { value: '' } });

    expect(screen.getByText('TypeScript')).toHaveAttribute('data-active', 'true');
  });
});
