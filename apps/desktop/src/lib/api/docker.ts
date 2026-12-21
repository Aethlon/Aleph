import { invoke } from '../transport';
import type { DockerContainer } from '../../store/types';

export type DockerContainersResult =
  | DockerContainer[]
  | { error: string; message?: string };

export async function getDockerContainers(workingDir: string): Promise<DockerContainersResult> {
  return invoke<DockerContainersResult>('get_docker_containers', { workingDir });
}

export async function dockerImages(): Promise<Array<{ repository: string; tag: string; id: string }>> {
  return invoke('docker_images');
}

export async function dockerDiskUsage(): Promise<string[]> {
  return invoke<string[]>('docker_disk_usage');
}

export async function dockerCleanup(kind: string): Promise<string> {
  return invoke<string>('docker_cleanup', { kind });
}

export async function dockerContainerAction(id: string, action: string): Promise<void> {
  return invoke('docker_container_action', { id, action });
}

export async function dockerContainerStats(id: string): Promise<{ cpu: string; memory: string; netIO: string; blockIO: string; pids: string }> {
  return invoke('docker_container_stats', { id });
}

export async function dockerContainerLogs(id: string, tail?: number): Promise<string[]> {
  return invoke<string[]>('docker_container_logs', { id, tail: tail || 100 });
}

export async function dockerNetworks(): Promise<Array<{ name: string; driver: string; scope: string }>> {
  return invoke('docker_networks');
}

export async function dockerVolumes(): Promise<Array<{ name: string; driver: string; mountpoint: string }>> {
  return invoke('docker_volumes');
}

export async function dockerComposeServices(dir: string): Promise<Array<{ name: string; status: string; ports: string }>> {
  return invoke('docker_compose_services', { dir });
}
