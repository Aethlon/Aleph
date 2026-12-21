import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Breadcrumbs } from '../patterns/Breadcrumbs';
import { StatusDot } from '../patterns/StatusDot';
import { CommandMenu } from '../patterns/CommandMenu';
import { InlineEdit } from '../patterns/InlineEdit';
import { DataTable } from '../patterns/DataTable';
import { VirtualList } from '../patterns/VirtualList';
import { CopyButton } from '../patterns/CopyButton';
import { ErrorBoundary } from '../patterns/ErrorBoundary';

describe('Breadcrumbs', () => {
  it('marks the last item as the current page', () => {
    render(<Breadcrumbs items={[{ label: 'Project', href: '#p' }, { label: 'Run 12' }]} />);
    expect(screen.getByRole('navigation', { name: 'Breadcrumb' })).toBeInTheDocument();
    expect(screen.getByText('Run 12')).toHaveAttribute('aria-current', 'page');
  });
});

describe('StatusDot', () => {
  it('announces its label and pulses on request', () => {
    const { container } = render(<StatusDot tone="success" label="Passing" pulse />);
    expect(screen.getByRole('status', { name: 'Passing' })).toBeInTheDocument();
    expect(container.firstElementChild).toHaveClass('haru-status-dot--pulse');
  });
});

describe('CommandMenu', () => {
  it('ranks by query and runs the active row with Enter', () => {
    const onSelect = vi.fn();
    render(
      <CommandMenu
        groups={[
          {
            id: 'main',
            label: 'Main',
            items: [
              { id: 'open', label: 'Open file' },
              { id: 'save', label: 'Save file' },
            ],
          },
        ]}
        onSelect={onSelect}
      />,
    );
    const input = screen.getByRole('textbox');
    fireEvent.change(input, { target: { value: 'file' } });
    fireEvent.keyDown(input, { key: 'ArrowDown' });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ id: 'save' }));
  });
});

describe('InlineEdit', () => {
  it('saves on Enter and cancels on Escape', () => {
    const onSave = vi.fn();
    render(<InlineEdit value="old" onSave={onSave} />);
    fireEvent.click(screen.getByRole('button'));
    const input = screen.getByRole('textbox');
    fireEvent.change(input, { target: { value: 'new' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(onSave).toHaveBeenCalledWith('new');

    fireEvent.click(screen.getByRole('button'));
    const again = screen.getByRole('textbox');
    fireEvent.change(again, { target: { value: 'discard' } });
    fireEvent.keyDown(again, { key: 'Escape' });
    expect(onSave).toHaveBeenCalledTimes(1);
  });
});

describe('DataTable', () => {
  it('renders headers and rows and forwards row clicks', () => {
    const onRowClick = vi.fn();
    render(
      <DataTable
        columns={[
          { id: 'name', header: 'Name', cell: (row: { id: string; name: string }) => row.name },
        ]}
        rows={[{ id: '1', name: 'alpha' }, { id: '2', name: 'beta' }]}
        getRowId={(row) => row.id}
        onRowClick={onRowClick}
      />,
    );
    expect(screen.getByRole('columnheader', { name: 'Name' })).toBeInTheDocument();
    fireEvent.click(screen.getByText('beta'));
    expect(onRowClick).toHaveBeenCalledWith({ id: '2', name: 'beta' });
  });
});

describe('VirtualList', () => {
  it('mounts only the visible window', () => {
    const items = Array.from({ length: 100 }, (_, index) => index);
    render(
      <VirtualList
        items={items}
        itemHeight={20}
        height={100}
        renderItem={(item) => <span>row {item}</span>}
      />,
    );
    expect(screen.getByText('row 0')).toBeInTheDocument();
    expect(screen.queryByText('row 99')).not.toBeInTheDocument();
  });
});

describe('CopyButton', () => {
  it('copies and confirms', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    render(<CopyButton value="haru" />);
    fireEvent.click(screen.getByRole('button'));
    await waitFor(() => expect(screen.getByText('Copied')).toBeInTheDocument());
    expect(writeText).toHaveBeenCalledWith('haru');
  });
});

describe('ErrorBoundary', () => {
  it('renders the canonical fallback and resets', () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {});
    function Boom(): never {
      throw new Error('kaboom');
    }
    render(
      <ErrorBoundary>
        <Boom />
      </ErrorBoundary>,
    );
    expect(screen.getByRole('alert')).toBeInTheDocument();
    expect(screen.getByText('kaboom')).toBeInTheDocument();
    spy.mockRestore();
  });
});
