import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { IconButton } from '../primitives/IconButton';
import { ToggleButton } from '../primitives/ToggleButton';
import { Switch } from '../primitives/Switch';
import { Checkbox } from '../primitives/Checkbox';
import { Accordion } from '../primitives/Accordion';
import { Combobox } from '../primitives/Combobox';
import { Skeleton } from '../primitives/Skeleton';

describe('IconButton', () => {
  it('is announced by its label and forwards clicks', () => {
    const onClick = vi.fn();
    render(<IconButton label="Close panel" icon={<span>×</span>} onClick={onClick} />);
    const button = screen.getByRole('button', { name: 'Close panel' });
    fireEvent.click(button);
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});

describe('ToggleButton', () => {
  it('reflects pressed state and toggles it', () => {
    const onPressedChange = vi.fn();
    render(<ToggleButton pressed={false} onPressedChange={onPressedChange}>Bold</ToggleButton>);
    const button = screen.getByRole('button', { name: 'Bold' });
    expect(button).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(button);
    expect(onPressedChange).toHaveBeenCalledWith(true);
  });
});

describe('Switch', () => {
  it('uses the switch role and checked state', () => {
    const onCheckedChange = vi.fn();
    render(<Switch checked={false} onCheckedChange={onCheckedChange} label="Wrap lines" />);
    const control = screen.getByRole('switch', { name: 'Wrap lines' });
    expect(control).toHaveAttribute('aria-checked', 'false');
    fireEvent.click(control);
    expect(onCheckedChange).toHaveBeenCalledWith(true);
  });
});

describe('Checkbox', () => {
  it('associates its label and description', () => {
    render(<Checkbox label="Enable indexer" description="Runs in the background" />);
    expect(screen.getByRole('checkbox', { name: /Enable indexer/ })).toBeInTheDocument();
    expect(screen.getByText('Runs in the background')).toBeInTheDocument();
  });
});

describe('Accordion', () => {
  it('expands one item at a time by default', () => {
    render(
      <Accordion
        items={[
          { id: 'a', title: 'First', content: 'First body' },
          { id: 'b', title: 'Second', content: 'Second body' },
        ]}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'First' }));
    expect(screen.getByText('First body')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Second' }));
    expect(screen.queryByText('First body')).not.toBeInTheDocument();
    expect(screen.getByText('Second body')).toBeInTheDocument();
  });
});

describe('Combobox', () => {
  it('filters options and selects one', () => {
    const onValueChange = vi.fn();
    render(
      <Combobox
        options={[
          { value: 'ts', label: 'TypeScript' },
          { value: 'rs', label: 'Rust' },
        ]}
        onValueChange={onValueChange}
      />,
    );
    const input = screen.getByRole('combobox');
    fireEvent.change(input, { target: { value: 'rus' } });
    expect(screen.queryByText('TypeScript')).not.toBeInTheDocument();
    fireEvent.mouseDown(screen.getByText('Rust'));
    expect(onValueChange).toHaveBeenCalledWith('rs');
  });
});

describe('Skeleton', () => {
  it('is decorative', () => {
    const { container } = render(<Skeleton width={40} height={8} />);
    expect(container.firstElementChild).toHaveAttribute('aria-hidden');
  });
});
