import { invoke } from '../transport';
import type { DaemonStatus } from './system';

/** A device paired with this machine. Tokens are stored hashed and shown once. */
export interface RemoteClientInfo {
  id: string;
  label: string;
  token_hint: string;
  created_at_ms: number;
  last_seen_at_ms: number | null;
  revoked_at_ms: number | null;
}

export interface RemotePairing {
  client: RemoteClientInfo;
  token: string;
}

export type RemoteServerStatus = DaemonStatus;

export async function remoteServerStart(port = 4318, lan = false): Promise<RemoteServerStatus> {
  return invoke<RemoteServerStatus>('remote_server_start', { port, lan });
}

export async function remoteServerStop(): Promise<void> {
  return invoke<void>('remote_server_stop');
}

export async function remoteServerStatus(): Promise<RemoteServerStatus> {
  return invoke<RemoteServerStatus>('remote_server_status');
}

/** Returns the plaintext token exactly once; store it on the paired device. */
export async function remotePairCreate(label: string): Promise<RemotePairing> {
  return invoke<RemotePairing>('remote_pair_create', { label });
}

export async function remotePairList(): Promise<RemoteClientInfo[]> {
  return (await invoke<RemoteClientInfo[] | null>('remote_pair_list')) ?? [];
}

export async function remotePairRevoke(id: string): Promise<void> {
  return invoke<void>('remote_pair_revoke', { id });
}
