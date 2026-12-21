export type SubAgentKind = 'knowledge' | 'edit' | 'create' | 'read' | 'verify' | 'plan' | 'research';

export interface SubAgentTask {
  id: string;
  description: string;
  targetFiles: string[];
  kind: SubAgentKind;
  context?: string;
  priority?: number;
  stage?: number;
  dependsOn?: string[];
  knowledgeNodes?: string[];
  maxTurns?: number;
  timeoutMs?: number;
  model?: string;
  parentSessionId: string;
}

export interface SubAgentFinding {
  type: 'symbol' | 'dependency' | 'issue' | 'decision' | 'finding';
  description: string;
  file?: string;
  details?: string;
}

export interface SubAgentResult {
  taskId: string;
  success: boolean;
  output: string;
  summary: string;
  findings: SubAgentFinding[];
  modifiedFiles: string[];
  tokensUsed: number;
  turnsUsed: number;
  timeMs: number;
  error?: string;
}

export interface SubAgentProgress {
  taskId: string;
  description: string;
  kind: SubAgentKind;
  status: 'pending' | 'running' | 'completed' | 'failed' | 'retrying';
  currentTool?: string;
  currentFile?: string;
  turnsUsed: number;
  timeMs: number;
  error?: string;
}
