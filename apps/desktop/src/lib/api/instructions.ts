import { invoke } from '../transport';

export interface AgentInstructions {
  main: string;
  subagents: Record<string, string>;
}

export function agentInstructionsGet(dir?: string | null): Promise<AgentInstructions> {
  return invoke<AgentInstructions>('agent_instructions_get', {
    dir: dir && dir.trim() ? dir : null,
  });
}

export function agentInstructionsSet(
  instructions: AgentInstructions,
  dir?: string | null,
): Promise<AgentInstructions> {
  return invoke<AgentInstructions>('agent_instructions_set', {
    dir: dir && dir.trim() ? dir : null,
    instructions,
  });
}
