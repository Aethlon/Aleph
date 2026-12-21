import { invoke } from '../transport';

export type RemoteAuthKind = 'key' | 'password';
export type RemoteServerStatus =
  | 'unknown'
  | 'connecting'
  | 'online'
  | 'error'
  | 'needs_credential'
  | 'host_key_unverified';

export interface RemoteServer {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  auth_kind: RemoteAuthKind;
  project_dir?: string | null;
  via_server_id?: string | null;
  tags: string[];
  fingerprint?: string | null;
  status: RemoteServerStatus;
  last_error?: string | null;
  last_connected_ms?: number | null;
  has_credential: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface RemoteServerInput {
  id?: string | null;
  name: string;
  host: string;
  port?: number;
  username: string;
  auth_kind: RemoteAuthKind;
  project_dir?: string | null;
  via_server_id?: string | null;
  tags?: string[];
}

export interface RemoteTestResult {
  ok: boolean;
  status: RemoteServerStatus;
  detail: string;
  fingerprint?: string | null;
  host_key_unverified: boolean;
  latency_ms?: number | null;
}

export interface RemoteCredentialInput {
  serverId: string;
  authKind: RemoteAuthKind;
  privateKey?: string;
  passphrase?: string;
  certificate?: string;
  password?: string;
}

export interface SftpEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified_ms?: number | null;
}

export interface SshConfigHost {
  alias: string;
  host_name: string;
  username: string;
  port: number;
  source: string;
  has_identity_file: boolean;
  has_proxy_jump: boolean;
  has_proxy_command: boolean;
  already_saved: boolean;
  saved_server_id?: string | null;
}

export interface SshConfigDiscovery {
  ssh_dir_present: boolean;
  config_path?: string | null;
  /** Generic reason the primary config could not be opened; never raw input. */
  primary_error?: string | null;
  hosts: SshConfigHost[];
  skipped_patterns: number;
  included_files: number;
  notes: string[];
}

export interface RemoteForward {
  id: string;
  server_id: string;
  server_name: string;
  bind_host: string;
  bind_port: number;
  target_host: string;
  target_port: number;
  created_at_ms: number;
}

export async function remoteServersList(projectDir?: string | null): Promise<RemoteServer[]> {
  return (await invoke<RemoteServer[] | null>('remote_server_list', {
    projectDir: projectDir ?? null,
  })) ?? [];
}

export function remoteServerSave(input: RemoteServerInput): Promise<RemoteServer> {
  return invoke<RemoteServer>('remote_server_save', { input });
}

/**
 * Read-only OpenSSH config discovery. It never connects, imports a key, or
 * evaluates Match/ProxyCommand; the result only describes literal Host aliases.
 */
export function remoteSshConfigDiscover(projectDir?: string | null): Promise<SshConfigDiscovery> {
  return invoke<SshConfigDiscovery>('remote_ssh_config_discover', {
    projectDir: projectDir ?? null,
  });
}

/** Save one discovered alias through the normal host-key/credential boundary. */
export function remoteSshConfigImport(
  alias: string,
  projectDir?: string | null,
): Promise<RemoteServer> {
  return invoke<RemoteServer>('remote_ssh_config_import', {
    alias,
    projectDir: projectDir ?? null,
  });
}

export function remoteServerDelete(serverId: string): Promise<void> {
  return invoke<void>('remote_server_delete', { serverId });
}

export function remoteServerStoreCredential(input: RemoteCredentialInput): Promise<void> {
  return invoke<void>('remote_server_store_credential', {
    serverId: input.serverId,
    authKind: input.authKind,
    privateKey: input.privateKey ?? null,
    passphrase: input.passphrase ?? null,
    certificate: input.certificate ?? null,
    password: input.password ?? null,
  });
}

export function remoteServerClearCredential(serverId: string): Promise<void> {
  return invoke<void>('remote_server_clear_credential', { serverId });
}

export function remoteServerTrust(serverId: string, fingerprint: string): Promise<void> {
  return invoke<void>('remote_server_trust', { serverId, fingerprint });
}

export function remoteServerTest(serverId: string): Promise<RemoteTestResult> {
  return invoke<RemoteTestResult>('remote_server_test', { serverId });
}

export function remoteSftpList(serverId: string, path: string): Promise<SftpEntry[]> {
  return invoke<SftpEntry[]>('remote_sftp_list', { serverId, path });
}

export function remoteSftpDownload(
  serverId: string,
  remotePath: string,
  localPath: string,
): Promise<number> {
  return invoke<number>('remote_sftp_download', { serverId, remotePath, localPath });
}

export function remoteSftpUpload(
  serverId: string,
  localPath: string,
  remotePath: string,
): Promise<number> {
  return invoke<number>('remote_sftp_upload', { serverId, localPath, remotePath });
}

export function remoteSftpMkdir(serverId: string, path: string): Promise<void> {
  return invoke<void>('remote_sftp_mkdir', { serverId, path });
}

export function remoteSftpRemove(serverId: string, path: string): Promise<void> {
  return invoke<void>('remote_sftp_remove', { serverId, path });
}

export function remoteForwardStart(input: {
  serverId: string;
  bindPort: number;
  targetHost: string;
  targetPort: number;
}): Promise<RemoteForward> {
  return invoke<RemoteForward>('remote_forward_start', {
    serverId: input.serverId,
    bindPort: input.bindPort,
    targetHost: input.targetHost,
    targetPort: input.targetPort,
  });
}

export async function remoteForwardList(): Promise<RemoteForward[]> {
  return (await invoke<RemoteForward[] | null>('remote_forward_list')) ?? [];
}

export function remoteForwardStop(forwardId: string): Promise<void> {
  return invoke<void>('remote_forward_stop', { forwardId });
}
