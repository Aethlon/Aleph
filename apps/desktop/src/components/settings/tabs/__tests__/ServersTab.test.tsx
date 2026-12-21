import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import ServersTab from '../ServersTab';
import { useHaruStore } from '../../../../store/haruStore';
import { useAgentPrefs } from '../../../../agent-window/prefs';
import {
  remoteForwardList,
  remoteServersList,
  remoteServerTest,
  remoteSftpList,
  remoteSshConfigDiscover,
  remoteSshConfigImport,
  type RemoteServer,
  type SshConfigDiscovery,
} from '../../../../lib/api/remoteServers';

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: vi.fn(),
  save: vi.fn(),
}));

vi.mock('../../../../lib/api/remoteServers', () => ({
  remoteForwardList: vi.fn(),
  remoteForwardStart: vi.fn(),
  remoteForwardStop: vi.fn(),
  remoteServerClearCredential: vi.fn(),
  remoteServerDelete: vi.fn(),
  remoteServerSave: vi.fn(),
  remoteServerStoreCredential: vi.fn(),
  remoteServerTest: vi.fn(),
  remoteServerTrust: vi.fn(),
  remoteServersList: vi.fn(),
  remoteSftpDownload: vi.fn(),
  remoteSftpList: vi.fn(),
  remoteSftpMkdir: vi.fn(),
  remoteSftpUpload: vi.fn(),
  remoteSshConfigDiscover: vi.fn(),
  remoteSshConfigImport: vi.fn(),
}));

const DISCOVERY: SshConfigDiscovery = {
  ssh_dir_present: true,
  config_path: 'config',
  hosts: [
    {
      alias: 'prod',
      host_name: 'prod.example.com',
      username: 'deploy',
      port: 2222,
      source: 'config',
      has_identity_file: true,
      has_proxy_jump: false,
      has_proxy_command: false,
      already_saved: false,
      saved_server_id: null,
    },
  ],
  skipped_patterns: 1,
  included_files: 0,
  notes: [],
};

beforeAll(() => {
  if (!globalThis.ResizeObserver) {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  }
});

const IMPORTED: RemoteServer = {
  id: 'srv-imported',
  name: 'prod',
  host: 'prod.example.com',
  port: 2222,
  username: 'deploy',
  auth_kind: 'key',
  project_dir: null,
  via_server_id: null,
  tags: ['ssh-config'],
  fingerprint: null,
  status: 'unknown',
  last_error: null,
  last_connected_ms: null,
  has_credential: false,
  created_at_ms: 1,
  updated_at_ms: 1,
};

describe('ServersTab SSH config discovery', () => {
  beforeEach(() => {
    useHaruStore.setState({ currentProject: null });
    useAgentPrefs.setState({ lastProjectPath: null });
    vi.mocked(remoteServersList).mockResolvedValue([]);
    vi.mocked(remoteForwardList).mockResolvedValue([]);
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue(DISCOVERY);
    vi.mocked(remoteSshConfigImport).mockResolvedValue(IMPORTED);
    vi.mocked(remoteServerTest).mockResolvedValue({
      ok: false,
      status: 'needs_credential',
      detail: 'Add a key credential.',
      fingerprint: null,
      host_key_unverified: false,
      latency_ms: null,
    });
  });

  it('automatically surfaces an SSH config alias and imports it without restarting', async () => {
    render(<ServersTab />);

    expect(await screen.findByText('SSH config')).toBeInTheDocument();
    await waitFor(() =>
      expect(remoteSshConfigDiscover).toHaveBeenCalledWith(null),
    );
    const row = await screen.findByRole('button', { name: /prod\.example\.com/ });
    fireEvent.click(row);

    await waitFor(() =>
      expect(remoteSshConfigImport).toHaveBeenCalledWith('prod', null),
    );
    expect(await screen.findByText(/imported from the SSH config/i)).toBeInTheDocument();
    expect(
      await screen.findByText(/All SSH config aliases are already saved/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/not saved/)).toBeNull();
    expect(remoteServerTest).not.toHaveBeenCalled();
    expect(remoteServersList).toHaveBeenCalledWith(null);
  });

  it('shows a readable state when no ~/.ssh folder exists', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...DISCOVERY,
      ssh_dir_present: false,
      config_path: null,
      hosts: [],
    });
    render(<ServersTab />);
    expect(
      await screen.findByText('No ~/.ssh folder was found on this computer.'),
    ).toBeInTheDocument();
    expect(screen.getByText('SSH config')).toBeInTheDocument();
  });

  it('shows a clear state when the primary SSH config is unreadable', async () => {
    vi.mocked(remoteSshConfigDiscover).mockResolvedValue({
      ...DISCOVERY,
      hosts: [],
      config_path: 'C:/Users/fake/.ssh/config',
      primary_error: 'The primary ~/.ssh/config could not be read as text.',
    });
    render(<ServersTab />);
    expect(
      await screen.findByText('The primary ~/.ssh/config could not be read as text.'),
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
  });

  it('shows a readable error state with retry when discovery fails', async () => {
    vi.mocked(remoteSshConfigDiscover).mockRejectedValueOnce(new Error('permission denied'));
    render(<ServersTab />);
    expect(await screen.findByText('Could not read ~/.ssh/config.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
  });

  it('switches between the saved list and the connection canvas', async () => {
    vi.mocked(remoteServersList).mockResolvedValue([IMPORTED]);
    render(<ServersTab />);

    expect(await screen.findByText('prod')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Canvas' }));

    const canvas = await screen.findByRole('region', { name: /Remote connections/i });
    expect(canvas).toBeInTheDocument();
    fireEvent.click(within(canvas).getByRole('button', { name: /prod/i }));
    expect(await screen.findByText('Global server')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'List' }));
    expect(screen.getByLabelText('Saved servers')).toBeInTheDocument();
  });

  it('opens the shared server-files browser from a saved server', async () => {
    vi.mocked(remoteServersList).mockResolvedValue([{ ...IMPORTED, has_credential: true }]);
    render(<ServersTab />);

    fireEvent.click(await screen.findByRole('button', { name: /prod/i }));
    fireEvent.click(screen.getByRole('button', { name: 'Files' }));

    const dialog = await screen.findByRole('dialog', { name: 'Files on prod' });
    expect(within(dialog).getByText('Browse files on prod')).toBeInTheDocument();
    expect(within(dialog).getByText(/Nothing connects on its own/)).toBeInTheDocument();
    expect(remoteSftpList).not.toHaveBeenCalled();
  });
});
