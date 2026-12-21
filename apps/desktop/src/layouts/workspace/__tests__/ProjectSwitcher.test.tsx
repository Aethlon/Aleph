import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';

const h = vi.hoisted(() => {
  const projects = [
    { id: 'a', name: 'Alpha', path: 'C:/work/alpha', added_at: 1, last_opened_at: 3 },
    { id: 'b', name: 'Beta', path: 'C:/work/beta', added_at: 2, last_opened_at: 2 },
  ];
  const state = {
    currentProject: projects[0],
    projects,
    selectProject: vi.fn(async () => {}),
    addProject: vi.fn(async () => projects[1]),
  };
  return {
    state,
    useHaruStore: (selector?: (s: typeof state) => unknown) => (selector ? selector(state) : state),
  };
});

vi.mock('../../../store/haruStore', () => ({ useHaruStore: h.useHaruStore }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(async () => null) }));

import ProjectSwitcher from '../ProjectSwitcher';

beforeEach(() => {
  h.state.selectProject.mockClear();
});

describe('ProjectSwitcher', () => {
  it('searches projects by name and selects a match', async () => {
    render(<ProjectSwitcher onBackToProjects={() => {}} />);
    fireEvent.click(screen.getByRole('button', { name: /Alpha/ }));

    const search = screen.getByRole('textbox', { name: 'Search projects' });
    expect(screen.getAllByRole('option')).toHaveLength(2);
    fireEvent.change(search, { target: { value: 'bet' } });
    expect(screen.getAllByRole('option')).toHaveLength(1);
    fireEvent.click(screen.getByRole('option', { name: /Beta/ }));
    expect(h.state.selectProject).toHaveBeenCalledWith(h.state.projects[1]);
  });

  it('closes on Escape and returns focus to the trigger', () => {
    render(<ProjectSwitcher onBackToProjects={() => {}} />);
    const trigger = screen.getByRole('button', { name: /Alpha/ });
    fireEvent.click(trigger);
    expect(screen.getByRole('dialog', { name: 'Switch project' })).toBeTruthy();
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Search projects' }), { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'Switch project' })).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
