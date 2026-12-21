import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { StateBlock } from '../patterns/StateBlock';
import { EmptyState } from '../patterns/EmptyState';
import { PageHeader } from '../patterns/PageHeader';
import { Toolbar } from '../patterns/Toolbar';
import { SettingRow } from '../patterns/SettingRow';
import { StatusChip } from '../patterns/StatusChip';
import { Kbd } from '../patterns/Kbd';

describe('StateBlock', () => {
  it('renders the sentence, hint and action', () => {
    render(
      <StateBlock
        icon={<span aria-hidden>icon</span>}
        sentence="Nothing here yet."
        hint="It will appear when a run starts."
        action={<button type="button">Open</button>}
      />,
    );
    expect(screen.getByText('Nothing here yet.')).toBeInTheDocument();
    expect(screen.getByText('It will appear when a run starts.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Open' })).toBeInTheDocument();
  });

  it('is an alert in the error tone and a status otherwise', () => {
    const { rerender } = render(
      <StateBlock icon={<span aria-hidden>icon</span>} sentence="Failed." tone="error" />,
    );
    expect(screen.getByRole('alert')).toBeInTheDocument();
    rerender(<StateBlock icon={<span aria-hidden>icon</span>} sentence="Working." busy />);
    expect(screen.getByRole('status', { name: 'Working' })).toBeInTheDocument();
  });
});

describe('EmptyState', () => {
  it('delegates to StateBlock', () => {
    render(
      <EmptyState
        icon={<span aria-hidden>icon</span>}
        title="No projects"
        description="Create one to begin."
        action={<button type="button">New</button>}
      />,
    );
    expect(screen.getByText('No projects')).toBeInTheDocument();
    expect(screen.getByText('Create one to begin.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'New' })).toBeInTheDocument();
  });
});

describe('PageHeader', () => {
  it('renders eyebrow, title, subtitle and actions', () => {
    render(
      <PageHeader
        eyebrow="Review"
        title="Runs"
        subtitle="All runs in this project"
        actions={<button type="button">Filter</button>}
      />,
    );
    expect(screen.getByText('Review')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Runs' })).toBeInTheDocument();
    expect(screen.getByText('All runs in this project')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Filter' })).toBeInTheDocument();
  });
});

describe('Toolbar', () => {
  it('exposes the toolbar role and its label', () => {
    render(
      <Toolbar label="Run actions">
        <button type="button">Abort</button>
      </Toolbar>,
    );
    const toolbar = screen.getByRole('toolbar', { name: 'Run actions' });
    expect(toolbar).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Abort' })).toBeInTheDocument();
  });
});

describe('SettingRow', () => {
  it('associates the label with its control', () => {
    render(
      <SettingRow
        label="Theme"
        description="Choose a palette"
        htmlFor="theme-select"
        control={<select id="theme-select" aria-label="Theme control" />}
      />,
    );
    expect(screen.getByText('Choose a palette')).toBeInTheDocument();
    expect(screen.getByLabelText('Theme')).toBe(screen.getByRole('combobox'));
  });
});

describe('StatusChip', () => {
  it('renders its label and an optional dot', () => {
    const { container } = render(
      <StatusChip tone="success" dot>
        Passed
      </StatusChip>,
    );
    expect(screen.getByText('Passed')).toBeInTheDocument();
    expect(container.querySelectorAll('span span').length).toBeGreaterThan(0);
  });
});

describe('Kbd', () => {
  it('renders a kbd element with the hint', () => {
    render(<Kbd>Ctrl K</Kbd>);
    const kbd = screen.getByText('Ctrl K');
    expect(kbd.tagName).toBe('KBD');
    expect(kbd).toHaveClass('haru-kbd');
  });
});
