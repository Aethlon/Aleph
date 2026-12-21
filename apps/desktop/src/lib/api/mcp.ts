import { invoke } from '../transport';

export interface McpServerDetail {
  name: string;
  command: string;
  url?: string | null;
  args: string[];
  env: Record<string, string>;
  connected: boolean;
  tool_count: number;
  /** Last connection failure (null when the server is healthy or unknown). */
  error?: string | null;
  /** Bounded tail of the server's stderr. */
  logs?: string[];
}

export interface McpSaveResult {
  ok: boolean;
  name: string;
  tool_count: number;
}

export interface McpRemoveResult {
  ok: boolean;
  removed?: string;
  error?: string;
}

export interface McpToolDetail {
  server: string;
  name: string;
  description?: string | null;
  input_schema?: unknown;
}

/** Emitted by the backend after every MCP reload (boot included). */
export const MCP_RELOADED_EVENT = 'mcp-reloaded';

export interface McpReloadedPayload {
  /** What caused the reload: `startup` or the config path that changed. */
  trigger: string;
  /** Servers alive after the reload. */
  connected: number;
  /** Server name to failure message for every server that would not start. */
  errors: Record<string, string>;
  /** Set when mcp.json itself could not be read or parsed. */
  config_error: string | null;
}

export async function listMcpServerDetails(): Promise<McpServerDetail[]> {
  return (await invoke<McpServerDetail[] | null>('mcp_list_details_cmd')) ?? [];
}

export function saveMcpServer(name: string, command: string, args: string[], env: Record<string, string>): Promise<McpSaveResult> {
  return invoke<McpSaveResult>('mcp_save_server_cmd', { name, command, args, env });
}

export function saveHostedMcpServer(name: string, url: string, headers: Record<string, string>): Promise<McpSaveResult> {
  return invoke<McpSaveResult>('mcp_save_server_cmd', { name, url, headers, command: '', args: [], env: {} });
}

export function removeMcpServer(name: string): Promise<McpRemoveResult> {
  return invoke<McpRemoveResult>('mcp_remove_server_cmd', { name });
}

export function disconnectMcpServer(name: string): Promise<string> {
  return invoke<string>('mcp_disconnect_server_cmd', { name });
}

export function reloadMcpServers(): Promise<string> {
  return invoke<string>('mcp_reload_all_cmd');
}

export async function listMcpTools(): Promise<McpToolDetail[]> {
  return (await invoke<McpToolDetail[] | null>('mcp_list_tools_cmd')) ?? [];
}

export function testMcpServer(name: string): Promise<number> {
  return invoke<number>('mcp_test_server_cmd', { name });
}
