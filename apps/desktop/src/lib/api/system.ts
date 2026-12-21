import { invoke } from '../transport';

export interface ResourceSummary {
  total_sessions: number;
  total_memory_mb: number;
  session_count_warn: boolean;
  memory_warn: boolean;
  idle_sessions: string[];
}

export interface DaemonStatus {
  running: boolean;
  listen_addr: string;
  active_sessions: number;
  base_url?: string;
  paired_clients?: number;
  remote_console?: string;
  lan_enabled?: boolean;
  lan_url?: string | null;
  lan_console?: string | null;
}

export async function daemonStart(port = 4318): Promise<DaemonStatus> {
  return invoke<DaemonStatus>('start_headless_daemon', { port });
}

export async function daemonStop(): Promise<void> {
  return invoke<void>('remote_server_stop');
}

export async function daemonStatus(): Promise<DaemonStatus> {
  return invoke<DaemonStatus>('daemon_status');
}

export async function detectLocalhostPorts(): Promise<number[]> {
  return invoke<number[]>('detect_localhost_ports');
}

export interface LoopbackProbe {
  reachable: boolean;
  url: string;
  host: string;
  port: number;
  error: string | null;
}

/** Whether a loopback dev server is listening, without mounting the iframe. */
export async function probeLoopbackPreview(url: string): Promise<LoopbackProbe> {
  return invoke<LoopbackProbe>('probe_loopback_preview', { url });
}

export interface BrowserPreviewStatus {
  open: boolean;
  url: string | null;
}

/** Open the loopback preview in a DevTools-enabled webview window. */
export async function openBrowserPreview(url: string): Promise<BrowserPreviewStatus> {
  return invoke<BrowserPreviewStatus>('browser_preview_open', { url });
}

export async function closeBrowserPreview(): Promise<void> {
  return invoke<void>('browser_preview_close');
}

export async function browserPreviewStatus(): Promise<BrowserPreviewStatus> {
  return invoke<BrowserPreviewStatus>('browser_preview_status');
}

export interface PortEntry {
  port: number;
  pid: number | null;
  process_name: string | null;
}

export async function detectLocalhostPortsDetailed(): Promise<PortEntry[]> {
  return invoke<PortEntry[]>('detect_localhost_ports_detailed');
}

export async function killPortOwner(pid: number): Promise<void> {
  return invoke('kill_port_owner', { pid });
}

export async function checkSystemDependencies(): Promise<{
  git_installed: boolean;
  git_version: string;
  docker_installed: boolean;
  docker_version: string;
  os_name: string;
  os_version: string;
  webview2_active: boolean;
  powershell_version: string;
}> {
  return invoke('check_system_dependencies');
}

export async function detectAvailableShells(): Promise<Array<{ name: string; path: string; available: boolean }>> {
  return invoke('detect_available_shells');
}

export async function openExternalUrl(url: string): Promise<void> {
  return invoke('open_external_url', { url });
}

export async function getResourceReport(): Promise<unknown> {
  return invoke('get_resource_report');
}

export async function getResourceSummary(): Promise<ResourceSummary> {
  return invoke<ResourceSummary>('get_resource_summary');
}

export async function setResourceLimits(
  maxSessions?: number,
  maxMemoryMbPerSession?: number,
  maxTotalMemoryMb?: number,
  warnMemoryThresholdPct?: number,
): Promise<void> {
  return invoke('set_resource_limits', {
    maxSessions,
    maxMemoryMbPerSession,
    maxTotalMemoryMb,
    warnMemoryThresholdPct,
  });
}
