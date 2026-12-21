import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import SftpBrowser from '../SftpBrowser';
import type { RemoteServer, SftpEntry } from '../../../lib/api/remoteServers';

const api = vi.hoisted(() => ({
  remoteServersList: vi.fn(),
  remoteSftpList: vi.fn(),
  remoteSftpDownload: vi.fn(),
  remoteSftpUpload: vi.fn(),
  remoteSftpMkdir: vi.fn(),
}));

const dialogs = vi.hoisted(() => ({
  open: vi.fn(),
  save: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({
  open: dialogs.open,
  save: dialogs.save,
}));

vi.mock('../../../lib/api/remoteServers', () => ({
  remoteServersList: api.remoteServersList,
  remoteSftpList: api.remoteSftpList,
  remoteSftpDownload: api.remoteSftpDownload,
  remoteSftpUpload: api.remoteSftpUpload,
  remoteSftpMkdir: api.remoteSftpMkdir,
}));

const STAGING: RemoteServer = {
  id: 'srv-staging',
  name: 'Staging build',
  host: 'staging.invalid',
  port: 22,
  username: 'deploy',
  auth_kind: 'key',
  project_dir: null,
  via_server_id: null,
  tags: ['fixture'],
  fingerprint: null,
  status: 'unknown',
  last_error: null,
  last_connected_ms: null,
  has_credential: true,
  created_at_ms: 1,
  updated_at_ms: 1,
};

const PREVIEW: RemoteServer = {
  ...STAGING,
  id: 'srv-preview',
  name: 'Preview build',
  host: 'preview.invalid',
  username: 'builder',
  status: 'needs_credential',
  has_credential: false,
};

const ROOT_ENTRIES: SftpEntry[] = [
  { name: 'logs', path: './logs', is_dir: true, size: 0, modified_ms: null },
  { name: 'artifact.zip', path: './artifact.zip', is_dir: false, size: 1536, modified_ms: null },
];

const LOG_ENTRIES: SftpEntry[] = [
  { name: 'deploy.log', path: './logs/deploy.log', is_dir: false, size: 42, modified_ms: null },
];

function mockServerList(servers: RemoteServer[] = [STAGING]) {
  api.remoteServersList.mockResolvedValue(servers);
}

beforeEach(() => {
  vi.clearAllMocks();
  mockServerList();
  api.remoteSftpList.mockImplementation(async (_serverId: string, path: string) =>
    path === './logs' ? LOG_ENTRIES : ROOT_ENTRIES,
  );
  api.remoteSftpDownload.mockResolvedValue(1536);
  api.remoteSftpUpload.mockResolvedValue(2048);
  api.remoteSftpMkdir.mockResolvedValue(undefined);
  dialogs.open.mockResolvedValue(null);
  dialogs.save.mockResolvedValue(null);
});

describe('SftpBrowser connection boundary', () => {
  it('lists saved servers but does not connect until Browse files is pressed', async () => {
    render(<SftpBrowser />);

    expect(await screen.findByText('Browse files on Staging build')).toBeInTheDocument();
    expect(api.remoteServersList).toHaveBeenCalledWith(null);
    expect(api.remoteSftpList).not.toHaveBeenCalled();
    expect(screen.getByText('Encrypted vault')).toBeInTheDocument();
  });

  it('passes the project root when loading project-scoped servers', async () => {
    render(<SftpBrowser projectDir="C:/fixture-project" />);
    await screen.findByText('Browse files on Staging build');
    expect(api.remoteServersList).toHaveBeenCalledWith('C:/fixture-project');
  });

  it('disables browsing when the selected server has no stored credential', async () => {
    render(<SftpBrowser servers={[PREVIEW]} />);

    expect(await screen.findByText('Browse files on Preview build')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Browse files' })).toBeDisabled();
    expect(screen.getByText(/Add a credential for this server/)).toBeInTheDocument();
    expect(screen.getByText('Credential needed')).toBeInTheDocument();
    expect(api.remoteSftpList).not.toHaveBeenCalled();
  });

  it('shows the saved-server empty state instead of a fake picker', async () => {
    mockServerList([]);
    render(<SftpBrowser />);

    expect(await screen.findByText('No saved servers yet')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Browse files' })).toBeNull();
  });
});

describe('SftpBrowser browsing', () => {
  it('browses the home directory and renders folders and files', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));

    await waitFor(() => expect(api.remoteSftpList).toHaveBeenCalledWith('srv-staging', '.'));
    expect(await screen.findByRole('button', { name: 'Open folder logs' })).toBeInTheDocument();
    expect(screen.getByText('artifact.zip')).toBeInTheDocument();
    expect(screen.getByText('1.5 KB')).toBeInTheDocument();
  });

  it('navigates into a folder and back through the breadcrumbs', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Open folder logs' }));

    await waitFor(() => expect(api.remoteSftpList).toHaveBeenLastCalledWith('srv-staging', './logs'));
    expect(await screen.findByText('deploy.log')).toBeInTheDocument();
    const crumbs = screen.getByRole('navigation', { name: 'Remote path' });
    expect(within(crumbs).getByText('Home')).toBeInTheDocument();
    expect(within(crumbs).getByText('logs')).toHaveAttribute('aria-current', 'page');

    fireEvent.click(within(crumbs).getByRole('button', { name: 'Home' }));
    await waitFor(() => expect(api.remoteSftpList).toHaveBeenLastCalledWith('srv-staging', '.'));
    expect(await screen.findByText('artifact.zip')).toBeInTheDocument();
  });

  it('filters the current folder without another network round trip', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    await screen.findByText('artifact.zip');

    fireEvent.change(screen.getByPlaceholderText('Filter this folder'), { target: { value: 'log' } });
    expect(screen.getByRole('button', { name: 'Open folder logs' })).toBeInTheDocument();
    expect(screen.queryByText('artifact.zip')).toBeNull();
    expect(api.remoteSftpList).toHaveBeenCalledTimes(1);
  });

  it('refreshes the open folder and walks up with the toolbar', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    await screen.findByText('artifact.zip');
    fireEvent.click(screen.getByRole('button', { name: 'Open folder logs' }));
    await screen.findByText('deploy.log');

    fireEvent.click(screen.getByRole('button', { name: 'Go up one folder' }));
    await waitFor(() => expect(api.remoteSftpList).toHaveBeenLastCalledWith('srv-staging', '.'));
    expect(await screen.findByText('artifact.zip')).toBeInTheDocument();

    const beforeRefresh = api.remoteSftpList.mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: 'Refresh this folder' }));
    await waitFor(() => expect(api.remoteSftpList.mock.calls.length).toBeGreaterThan(beforeRefresh));
    expect(api.remoteSftpList).toHaveBeenLastCalledWith('srv-staging', '.');
    expect(await screen.findByText('artifact.zip')).toBeInTheDocument();
  });
});

describe('SftpBrowser files', () => {
  it('uploads only after the OS picker returns a file', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    await screen.findByText('artifact.zip');

    fireEvent.click(screen.getByRole('button', { name: 'Upload' }));
    expect(api.remoteSftpUpload).not.toHaveBeenCalled();

    dialogs.open.mockResolvedValue('C:\\fixtures\\upload.zip');
    fireEvent.click(screen.getByRole('button', { name: 'Upload' }));

    await waitFor(() =>
      expect(api.remoteSftpUpload).toHaveBeenCalledWith('srv-staging', 'C:\\fixtures\\upload.zip', './upload.zip'),
    );
    expect(await screen.findByText('Uploaded upload.zip.')).toBeInTheDocument();
  });

  it('downloads to the path chosen in the save picker', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    await screen.findByText('artifact.zip');

    dialogs.save.mockResolvedValue('C:\\fixtures\\artifact.zip');
    fireEvent.click(screen.getByRole('button', { name: 'Download artifact.zip' }));

    await waitFor(() =>
      expect(api.remoteSftpDownload).toHaveBeenCalledWith(
        'srv-staging',
        './artifact.zip',
        'C:\\fixtures\\artifact.zip',
      ),
    );
    expect(await screen.findByText('Downloaded artifact.zip (1.5 KB).')).toBeInTheDocument();
  });

  it('creates one folder, rejecting a slash in the name', async () => {
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));
    await screen.findByText('artifact.zip');

    fireEvent.click(screen.getByRole('button', { name: 'New folder' }));
    const dialog = await screen.findByRole('dialog', { name: 'New folder' });
    const input = within(dialog).getByRole('textbox');
    fireEvent.change(input, { target: { value: 'releases/2026' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Create folder' }));
    expect(await within(dialog).findByRole('alert')).toHaveTextContent(/Use one folder name/);
    expect(api.remoteSftpMkdir).not.toHaveBeenCalled();

    fireEvent.change(input, { target: { value: 'releases' } });
    fireEvent.click(within(dialog).getByRole('button', { name: 'Create folder' }));

    await waitFor(() => expect(api.remoteSftpMkdir).toHaveBeenCalledWith('srv-staging', './releases'));
    expect(await screen.findByText('Created releases.')).toBeInTheDocument();
  });
});

describe('SftpBrowser failures', () => {
  it('shows an SFTP host-key error without a trust bypass', async () => {
    api.remoteSftpList.mockRejectedValueOnce(new Error('Trust the host key for Staging build first.'));
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Trust the host key for Staging build first.');
    expect(alert).toHaveTextContent('Verify the fingerprint in Settings → Servers');
    expect(within(alert).queryByRole('button', { name: /trust/i })).toBeNull();
    expect(within(alert).getByRole('button', { name: 'Try again' })).toBeEnabled();
    expect(api.remoteSftpList).toHaveBeenCalledTimes(1);
  });

  it('retries an ordinary listing failure without leaving the path', async () => {
    api.remoteSftpList.mockRejectedValueOnce(new Error('Could not list /: permission denied'));
    render(<SftpBrowser />);
    fireEvent.click(await screen.findByRole('button', { name: 'Browse files' }));

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Could not list /: permission denied');
    fireEvent.click(within(alert).getByRole('button', { name: 'Try again' }));

    await waitFor(() => expect(api.remoteSftpList).toHaveBeenCalledTimes(2));
    expect(await screen.findByText('artifact.zip')).toBeInTheDocument();
  });

  it('does not browse automatically when the server selection changes', async () => {
    render(<SftpBrowser servers={[STAGING, PREVIEW]} />);
    const select = await screen.findByLabelText('Server');
    fireEvent.change(select, { target: { value: 'srv-preview' } });

    expect(await screen.findByText('Browse files on Preview build')).toBeInTheDocument();
    expect(api.remoteSftpList).not.toHaveBeenCalled();
  });
});
