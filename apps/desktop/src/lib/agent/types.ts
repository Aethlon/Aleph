export type TerminalAgentMode = 'command' | 'prompt';
export type CommandRiskLevel = 'safe' | 'confirm' | 'blocked';

export interface ActivityItem {
  id: string;
  type: 'thinking' | 'memory' | 'command' | 'safety' | 'tool' | 'pipeline' | 'files';
  label: string;
  status: 'pending' | 'running' | 'done' | 'failed';
  timestamp: number;
  details?: string;
  exit_code?: number;
  risk?: 'safe' | 'confirm' | 'blocked';
}

export interface TerminalAgentResolution {
  mode: TerminalAgentMode;
  command: string;
  explanation: string;
  requires_confirmation: boolean;
  safety: CommandSafetyReport;
  /** Harness runs: final summary of the completed task. */
  summary?: string;
  /** Harness runs: error message when the run failed. */
  error?: string;
  /** Harness runs: rendered timeline parts (re-applied after history reload). */
  parts?: import('./stream/types').MessagePart[];
}

export interface CommandSafetyLine {
  command: string;
  level: CommandRiskLevel;
  reason: string;
}

export interface CommandSafetyReport {
  level: CommandRiskLevel;
  reason: string;
  lines: CommandSafetyLine[];
  requiresConfirmation: boolean;
  blocked: boolean;
  sandboxRecommended: boolean;
}

export interface TaggedFile {
  mention: string;   // raw @mention text
  path: string;      // resolved absolute path
  content: string;   // file content (truncated at 400 lines for context)
  lines: number;     // total line count
  truncated: boolean;
}

export type MemoryCommand =
  | { op: 'set';    key: string; value: string }
  | { op: 'delete'; key: string }
  | { op: 'list' }
  | { op: 'search'; query: string };

export interface DiagnosticError {
  filePath: string;
  line: number;
  column: number;
  message: string;
  severity: 'error' | 'warning';
  code?: string;
}

export interface CheckError {
  filePath: string;
  line: number;
  message: string;
  severity: 'error' | 'warning';
}

export interface ProviderConfig {
  id: string;
  name: string;
  providerType: string;
  baseUrl: string;
  apiKey: string;
  models: string[];
  activeModel: string;
  connected: boolean;
  createdAt: number;
}
