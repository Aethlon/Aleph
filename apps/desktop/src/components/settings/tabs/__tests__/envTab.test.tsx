/**
 * The env tab is the only place a project's .env file is shown in full.
 *
 * These assertions pin the parts a visual review cannot: the current project
 * opens without a second click, values start masked, and edits only reach disk
 * through the explicit Save action.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import EnvTab from '../EnvTab';
import { useHaruStore } from '../../../../store/haruStore';

const PROJECT = {
  id: 'p1',
  name: 'HARU',
  path: 'C:/work/haru',
  added_at: 0,
  last_opened_at: 0,
  trusted: true,
};

const FILES = [
  {
    name: '.env',
    path: 'C:/work/haru/.env',
    keys: [
      { key: 'OPENAI_API_KEY', has_value: true },
      { key: 'HARU_ENV', has_value: true },
      { key: 'OPTIONAL_FLAG', has_value: false },
    ],
  },
];

const ENTRIES = [
  { key: 'OPENAI_API_KEY', value: 'sk-test-secret' },
  { key: 'HARU_ENV', value: 'development' },
  { key: 'OPTIONAL_FLAG', value: '' },
];

beforeEach(() => {
  cleanup();
  useHaruStore.setState({
    projects: [PROJECT],
    currentProject: PROJECT,
    selectedProject: PROJECT,
    loadProjects: async () => {},
  });
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => {
    if (command === 'secrets_env_files') return FILES;
    if (command === 'secrets_env_file_read') return ENTRIES;
    if (command === 'secrets_env_file_write') return undefined;
    return null;
  });
});

afterEach(() => {
  cleanup();
});

describe('EnvTab', () => {
  it('opens the current project, keeps values masked, and shows set/empty state', async () => {
    render(<EnvTab />);

    expect(await screen.findByDisplayValue('OPENAI_API_KEY')).toBeInTheDocument();
    const masked = screen.getByLabelText('Value for OPENAI_API_KEY') as HTMLInputElement;
    expect(masked.type).toBe('password');
    expect(screen.getAllByText('Set')).toHaveLength(2);
    expect(screen.getAllByText('Empty')).toHaveLength(1);

    fireEvent.click(screen.getByRole('button', { name: 'Reveal values' }));
    expect((screen.getByLabelText('Value for OPENAI_API_KEY') as HTMLInputElement).type).toBe('text');
    expect(screen.getByText('Values visible')).toBeInTheDocument();
  });

  it('adds and removes a key, and only writes on Save', async () => {
    render(<EnvTab />);
    await screen.findByDisplayValue('OPENAI_API_KEY');

    fireEvent.click(screen.getByRole('button', { name: 'Add key' }));
    expect(screen.getByLabelText('Value for NEW_KEY')).toBeInTheDocument();
    expect(screen.getByText('Unsaved changes')).toBeInTheDocument();
    expect(invokeMock).not.toHaveBeenCalledWith('secrets_env_file_write', expect.anything());

    fireEvent.click(screen.getByRole('button', { name: 'Remove NEW_KEY' }));
    expect(screen.queryByLabelText('Value for NEW_KEY')).toBeNull();

    fireEvent.change(screen.getByLabelText('Value for OPENAI_API_KEY'), {
      target: { value: 'sk-test-rotated' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        'secrets_env_file_write',
        expect.objectContaining({
          path: 'C:/work/haru/.env',
          entries: expect.arrayContaining([
            { key: 'OPENAI_API_KEY', value: 'sk-test-rotated' },
          ]),
        }),
      );
    });
  });
});
