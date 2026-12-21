import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { RocketIcon } from '@phosphor-icons/react';
import { ActionBar } from '../components/ActionBar';
import { EntityCard } from '../components/EntityRow';
import { FieldList } from '../components/FieldList';
import type { CrewActionConfig, CrewActionContext, CrewFieldConfig } from '../config';

/**
 * The config-driven contract: a new field or action must render from config
 * alone. These tests use a throwaway entity + config, not the real Crew ones,
 * which is exactly the point - the renderer cannot know about either.
 */

interface Widget {
  id: string;
  title: string;
  owner: string;
}

const widget: Widget = { id: 'w-1', title: 'Widget one', owner: 'ada' };

const fields: CrewFieldConfig<Widget>[] = [
  { id: 'owner', label: 'Owner', value: (w) => w.owner },
  { id: 'missing', label: 'Missing', value: () => '', hideWhenEmpty: true },
  { id: 'extra', label: 'Custom field', value: (w) => `custom:${w.id}`, format: 'mono', wide: true },
];

describe('FieldList is driven by config', () => {
  it('renders every declared field, hides empty ones and keeps custom fields', () => {
    render(<FieldList entity={widget} fields={fields} />);
    expect(screen.getByText('Owner')).toBeInTheDocument();
    expect(screen.getByText('ada')).toBeInTheDocument();
    expect(screen.getByText('Custom field')).toBeInTheDocument();
    expect(screen.getByText('custom:w-1')).toBeInTheDocument();
    expect(screen.queryByText('Missing')).not.toBeInTheDocument();
  });

  it('adds a field by adding one config entry - no component change', () => {
    const extended: CrewFieldConfig<Widget>[] = [
      ...fields,
      { id: 'shout', label: 'Shout', value: (w) => `${w.title.toUpperCase()}!` },
    ];
    const { rerender } = render(<FieldList entity={widget} fields={fields} />);
    expect(screen.queryByText('Shout')).not.toBeInTheDocument();
    rerender(<FieldList entity={widget} fields={extended} />);
    expect(screen.getByText('Shout')).toBeInTheDocument();
    expect(screen.getByText('WIDGET ONE!')).toBeInTheDocument();
  });
});

describe('EntityCard renders a selectable summary', () => {
  it('is a button with the title, fields and selected state', () => {
    const onSelect = vi.fn();
    render(
      <EntityCard
        entity={widget}
        title={widget.title}
        fields={fields}
        selected
        onSelect={onSelect}
        ariaLabel="Open widget"
      />,
    );
    const button = screen.getByRole('button', { name: 'Open widget' });
    expect(button).toHaveAttribute('aria-current', 'true');
    expect(button).toHaveAttribute('data-selected', 'true');
    expect(screen.getByText('Widget one')).toBeInTheDocument();
    fireEvent.click(button);
    expect(onSelect).toHaveBeenCalledTimes(1);
  });
});

describe('ActionBar runs configured actions', () => {
  const context: CrewActionContext = {
    refresh: vi.fn(),
    notify: vi.fn(),
  };

  const actions: CrewActionConfig<Widget>[] = [
    {
      id: 'launch',
      label: 'Launch',
      icon: RocketIcon,
      run: vi.fn(async () => undefined),
    },
    {
      id: 'hidden',
      label: 'Never',
      icon: RocketIcon,
      visible: () => false,
      run: vi.fn(async () => undefined),
    },
    {
      id: 'boom',
      label: 'Boom',
      icon: RocketIcon,
      run: async () => {
        throw { kind: 'unauthorized', message: 'Token refused.' };
      },
    },
  ];

  it('renders only visible actions and runs the clicked one', async () => {
    render(<ActionBar entity={widget} actions={actions} context={context} label="Widget actions" />);
    expect(screen.queryByText('Never')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Launch/ }));
    await waitFor(() => expect(actions[0].run).toHaveBeenCalledWith(widget, context));
  });

  it('routes a thrown failure to the notice strip, typed', async () => {
    render(<ActionBar entity={widget} actions={actions} context={context} label="Widget actions" />);
    fireEvent.click(screen.getByRole('button', { name: /Boom/ }));
    await waitFor(() => expect(context.notify).toHaveBeenCalledWith('Token refused.', 'error'));
  });
});
