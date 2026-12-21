import { invoke } from '../transport';

export interface SshHost {
  label: string;
  host: string;
  port: number;
  user: string;
  identityFile?: string;
}

export interface SshEntry {
  name: string;
  isDir: boolean;
}

export interface GithubRun {
  id: number;
  name: string;
  displayTitle: string;
  branch: string;
  event: string;
  status: string;
  conclusion: string | null;
  createdAt: string;
  htmlUrl: string;
}

export interface GithubRepo {
  owner: string;
  repo: string;
  provider: string;
}

export interface TunnelInfo {
  id: string;
  label: string;
  localPort: number;
  remoteHost: string;
  remotePort: number;
  pid: number;
}

export function githubActionsRepo(dir: string): Promise<GithubRepo> {
  return invoke('github_actions_repo', { dir });
}

export function githubActionsRuns(dir: string, limit = 20): Promise<GithubRun[]> {
  return invoke('github_actions_runs', { dir, limit });
}

export function sshTest(host: SshHost): Promise<string> {
  return invoke('ssh_test', { host });
}

export function sshExec(host: SshHost, command: string): Promise<string> {
  return invoke('ssh_exec', { host, command });
}

export function sshListDir(host: SshHost, path: string): Promise<SshEntry[]> {
  return invoke('ssh_list_dir', { host, path });
}

export function sshReadFile(host: SshHost, path: string): Promise<string> {
  return invoke('ssh_read_file', { host, path });
}

export function sshWriteFile(host: SshHost, path: string, content: string): Promise<void> {
  return invoke('ssh_write_file', { host, path, content });
}

export function sshTunnelStart(
  host: SshHost,
  localPort: number,
  remoteHost: string,
  remotePort: number,
): Promise<TunnelInfo> {
  return invoke('ssh_tunnel_start', { host, localPort, remoteHost, remotePort });
}

export function sshTunnelList(): Promise<TunnelInfo[]> {
  return invoke('ssh_tunnel_list');
}

export function sshTunnelStop(id: string): Promise<void> {
  return invoke('ssh_tunnel_stop', { id });
}

/** The `ssh` command line the terminal panel will spawn. */
export function sshTerminalCommand(host: SshHost): string {
  const parts = ['ssh'];
  if (host.identityFile?.trim()) parts.push('-i', `"${host.identityFile.trim()}"`);
  parts.push('-p', String(host.port));
  parts.push(`${host.user}@${host.host}`);
  return parts.join(' ');
}
