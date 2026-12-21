/**
 * Built-in specialists that can own an automation. The id is persisted on the
 * scheduled task and mapped to a role prompt by the backend runner.
 */
export type AutomationAgent = 'haru' | 'pr-review' | 'bug-hunter' | 'code-review';

export interface AutomationAgentOption {
  id: AutomationAgent;
  label: string;
  short: string;
  detail: string;
}

export const AUTOMATION_AGENTS: AutomationAgentOption[] = [
  {
    id: 'haru',
    label: 'Aleph',
    short: 'General',
    detail: 'General workspace agent. Good for build checks, reports, and changes.',
  },
  {
    id: 'pr-review',
    label: 'PR Reviewer',
    short: 'Read-only review',
    detail: 'Reviews the working-tree diff and reports findings. Never edits.',
  },
  {
    id: 'bug-hunter',
    label: 'Bug Hunter',
    short: 'Reproduce + fix',
    detail: 'Reproduces a defect, isolates the root cause, fixes it minimally, and proves it.',
  },
  {
    id: 'code-review',
    label: 'Code Reviewer',
    short: 'Review changes',
    detail: 'Reviews changed code for correctness, security, regressions, and missing tests.',
  },
];

export function normalizeAutomationAgent(raw: string | null | undefined): AutomationAgent {
  const value = (raw ?? '').trim().toLowerCase();
  return (AUTOMATION_AGENTS.find((a) => a.id === value)?.id ?? 'haru') as AutomationAgent;
}

export function automationAgent(raw: string | null | undefined): AutomationAgentOption {
  const id = normalizeAutomationAgent(raw);
  return AUTOMATION_AGENTS.find((a) => a.id === id) ?? AUTOMATION_AGENTS[0];
}
