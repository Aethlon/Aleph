/**
 * Storage tab: show a real total/category breakdown, persist the retention
 * choice, and delete old sessions only after a review that defaults to keeping
 * everything. The invoke layer is mocked, so no real database or log file is
 * touched.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import StorageTab from '../tabs/StorageTab';
import { useHaruStore } from '../../../store/haruStore';
import {
  STORAGE_RETENTION_DEFAULT,
  useStorageSettings,
} from '../../../lib/storageSettings';

const DAY = 24 * 60 * 60 * 1000;
const NOW = Date.now();

const REPORT = {
  total_bytes: 4096,
  entries: [
    { id: 'project-databases', label: 'Project databases', bytes: 2048, path: '/data/projects', detail: 'Per-project SQLite files' },
    { id: 'logs', label: 'Logs', bytes: 1024, path: '/logs', detail: 'Rotated logs' },
    { id: 'app-data', label: 'App data & cache', bytes: 1024, path: '/data', detail: 'Temporary files' },
    { id: 'empty', label: 'Empty category', bytes: 0, path: '/empty', detail: 'Nothing yet' },
  ],
  log_path: '/logs',
  app_data_path: '/data',
  measured_at_ms: NOW,
  from_cache: false,
};

function session(
  id: string,
  thread: string,
  prompt: string,
  ageDays: number,
  status = 'completed',
) {
  return {
    session_id: id,
    thread_id: thread,
    dir: '/p',
    status,
    mode: 'build',
    prompt,
    turns_used: 1,
    started_at_ms: NOW - ageDays * DAY,
    current_stage: '',
  };
}

beforeEach(() => {
  cleanup();
  localStorage.clear();
  useStorageSettings.setState({ retentionDays: STORAGE_RETENTION_DEFAULT });
  useHaruStore.setState({
    projects: [
      { id: 'p1', name: 'Project', path: '/p', added_at: 0, last_opened_at: 0, trusted: true },
    ],
  });
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => {
    if (command === 'storage_report') return REPORT;
    if (command === 'harness_list_sessions_for_cleanup') {
      return [
        session('new', 'new-thread', 'Fresh work', 1),
        session('old', 'old-thread', 'Old work', 60),
        session('running', 'running-thread', 'Running work', 60, 'running'),
        session('queued', 'queued-thread', 'Queued work', 60, 'queued'),
      ];
    }
    if (command === 'harness_thread_delete') {
      return { deleted_runs: 1, deleted_events: 3, deleted_turn_items: 2, removed_sessions: ['old'] };
    }
    if (command === 'storage_clean') {
      return { freed_bytes: 1024, removed_logs: 1, vacuumed_databases: 2 };
    }
    return undefined;
  });
});

describe('Storage tab', () => {
  it('shows the total and each category, including logs', async () => {
    render(<StorageTab />);
    expect(await screen.findByText('4 KB')).toBeInTheDocument();
    expect(screen.getByText('Project databases')).toBeInTheDocument();
    expect(screen.getByText('Logs')).toBeInTheDocument();
    const logs = screen.getByRole('button', { name: /^Logs:/ });
    logs.focus();
    expect(await screen.findByText('/logs')).toBeInTheDocument();
  });

  it('renders one proportional segmented bar with a focusable legend and zero categories', async () => {
    render(<StorageTab />);
    await screen.findByText('4 KB');

    const bar = screen.getByRole('img', { name: /Storage usage total 4 KB/ });
    expect(bar).toBeInTheDocument();
    expect(bar.getAttribute('aria-label')).toContain('Project databases 2 KB');
    const segments = Array.from(bar.querySelectorAll('span'));
    expect(segments.map((segment) => segment.style.flexGrow)).toEqual([
      '2048',
      '1024',
      '1024',
      '0',
    ]);

    const dbSegment = screen.getByRole('button', { name: /^Project databases:/ });
    dbSegment.focus();
    expect(await screen.findByText('Per-project SQLite files')).toBeInTheDocument();

    const empty = screen.getByRole('button', { name: /^Empty category:/ });
    expect(empty).toHaveTextContent('0 B');
    expect(empty).toHaveTextContent('0%');

    fireEvent.mouseEnter(segments[1]);
    expect(await screen.findByText('Rotated logs')).toBeInTheDocument();
  });

  it('persists the retention choice', async () => {
    render(<StorageTab />);
    await screen.findByText('4 KB');
    const input = screen.getByLabelText('Log and session retention in days value') as HTMLInputElement;
    fireEvent.change(input, { target: { value: '90' } });
    fireEvent.blur(input);
    expect(useStorageSettings.getState().retentionDays).toBe(90);
    const persisted = JSON.parse(localStorage.getItem('haru-storage-settings') ?? '{}');
    expect(persisted.state.retentionDays).toBe(90);
  });

  it('reviews old sessions, defaults to keeping them, and deletes only the unticked ones', async () => {
    render(<StorageTab />);
    await screen.findByText('4 KB');
    fireEvent.click(screen.getByRole('button', { name: 'Review old sessions' }));

    expect(await screen.findByText('Old work')).toBeInTheDocument();
    // A recent thread and a live one are not cleanup candidates.
    expect(screen.queryByText('Fresh work')).not.toBeInTheDocument();
    expect(screen.queryByText('Running work')).not.toBeInTheDocument();
    expect(screen.queryByText('Queued work')).not.toBeInTheDocument();

    // Keeping is the default, so the delete action is disabled until the user
    // deliberately opts this thread into deletion and confirms.
    const deleteButton = screen.getByRole('button', { name: /Delete 0 sessions/ });
    expect(deleteButton).toBeDisabled();

    fireEvent.click(screen.getByLabelText('Keep Old work'));
    fireEvent.click(screen.getByRole('checkbox', { name: /I understand/ }));
    const confirmDelete = screen.getByRole('button', { name: 'Delete 1 session' });
    expect(confirmDelete).toBeEnabled();
    fireEvent.click(confirmDelete);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('harness_thread_delete', {
        threadId: 'old-thread',
        dir: '/p',
      });
    });
    expect(invokeMock).not.toHaveBeenCalledWith('harness_thread_delete', {
      threadId: 'new-thread',
      dir: '/p',
    });
    expect(invokeMock).not.toHaveBeenCalledWith('harness_thread_delete', {
      threadId: 'running-thread',
      dir: '/p',
    });
    expect(invokeMock).not.toHaveBeenCalledWith('harness_thread_delete', {
      threadId: 'queued-thread',
      dir: '/p',
    });
  });
});
