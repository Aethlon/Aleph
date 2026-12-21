export type StreamEvent =
  | { type: 'text_delta'; content: string }
  | { type: 'reasoning_delta'; content: string }
  | { type: 'tool_call_start'; id: string; name: string; arguments: Record<string, unknown> }
  | { type: 'tool_call_end'; id: string; name: string; output: string }
  | { type: 'file_changed'; path: string; action: string }
  | { type: 'step_finish'; files_changed?: string[]; usage?: TokenUsage }
  | { type: 'finish'; explanation: string; summary?: string }
  | { type: 'error'; message: string; recoverable: boolean }
  | { type: 'sub_agent_progress'; agent_id: string; status: string; detail?: string }
  | { type: 'phase_entered'; stage: string; session_id?: string }
  | { type: 'memory_updated'; scope: string; kind: string; summary?: string; session_id?: string }
  | { type: 'session_event'; name: string; payload: Record<string, unknown> };

export interface TokenUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cost: number;
}

export interface StreamConfig {
  endpoint_url: string;
  api_key?: string;
  model: string;
  provider: string;
  max_tokens?: number;
  temperature?: number;
}

export interface TextPart {
  type: 'text';
  text: string;
  isComplete: boolean;
}

export interface ReasoningPart {
  type: 'reasoning';
  text: string;
  isComplete: boolean;
}

export interface ToolPart {
  type: 'tool_call';
  id: string;
  name: string;
  arguments: Record<string, unknown>;
  output?: string;
  status: 'pending' | 'running' | 'completed' | 'error';
  error?: string;
}

export interface FilePart {
  type: 'file';
  path: string;
  action: string;
}

export interface StepPart {
  type: 'step';
  files_changed: string[];
  usage?: TokenUsage;
}

/** Workflow-kernel stage badge (understand/explore/plan/build/verify/reflect). */
export interface PhasePart {
  type: 'phase';
  stage: string;
}

/** Memory commit notification (compaction / episodic / shared). */
export interface MemoryPart {
  type: 'memory';
  scope: string;
  kind: string;
  summary?: string;
}

export type MessagePart = TextPart | ReasoningPart | ToolPart | FilePart | StepPart | PhasePart | MemoryPart;
