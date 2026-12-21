import { invoke } from '../transport';

export type PlanStepKind = 'RetrieveMore' | 'ReadFile' | 'CreateFile' | 'EditFile' | 'RunCommand' | 'Verify' | 'Research' | 'GenerateArtifact' | 'Task' | 'Stop';

export interface PlanStep {
  step_index: number;
  description: string;
  kind: PlanStepKind;
  target_file?: string;
  status: 'pending' | 'running' | 'done' | 'failed';
  dependencies: number[]; // step_index values
  subAgentKind?: 'knowledge' | 'edit' | 'create' | 'read' | 'verify';
  /** Editable detail lines; used by the agent-window plan editor. */
  requirements?: string;
}

export interface ExecutionPlan {
  goal: string;
  steps: PlanStep[];
  answerability?: number;
  created_at: number;
}

/** One `agent_list_dir` row. The command returns a flat list, but this reader
 *  has always tolerated bare names and a wrapper object carrying `entries`. */
interface PlanDirEntry {
  name?: string;
  path?: string;
}

type PlanDirListing = Array<PlanDirEntry | string> & { entries?: Array<PlanDirEntry | string> };

export async function loadLatestPlan(dir: string): Promise<ExecutionPlan | null> {
  try {
    const dirResult = await invoke<PlanDirListing>('agent_list_dir', { sandboxRoot: dir, path: '.haru/artifacts' }).catch(() => null);
    if (!dirResult) return null;

    const planFiles = (dirResult.entries || dirResult || [])
      .filter((e) => typeof e === 'string' ? e.startsWith('plan-') : !!e.name?.startsWith('plan-'))
      .map((e) => typeof e === 'string' ? e : e.name as string);

    if (planFiles.length === 0) return null;

    const latest = planFiles.sort().reverse()[0];
    const content = await invoke<{ content: string }>('agent_read_file', { sandboxRoot: dir, path: `.haru/artifacts/${latest}` }).catch(() => null);
    if (!content?.content) return null;

    return JSON.parse(content.content);
  } catch {
    return null;
  }
}

export async function savePlan(dir: string, plan: ExecutionPlan): Promise<string> {
  const filename = `plan-${Date.now()}.json`;
  const content = JSON.stringify(plan, null, 2);
  // `dir` (not the active project) is the scope: the path is built from it,
  // so scoping to the open project would refuse plans for any other dir.
  await invoke('fs_write_file', { path: `${dir}/.haru/artifacts/${filename}`, content, sandboxRoot: dir });
  return filename;
}

export function findNextPendingSteps(steps: PlanStep[]): PlanStep[] {
  const completed = new Set(
    steps.filter((s) => s.status === 'done' || s.status === 'failed').map((s) => s.step_index),
  );
  return steps.filter(
    (s) => s.status === 'pending' && s.dependencies.every((d) => completed.has(d)),
  );
}

export function updateStepStatus(
  steps: PlanStep[],
  stepIndex: number,
  status: PlanStep['status'],
): PlanStep[] {
  return steps.map((s) =>
    s.step_index === stepIndex ? { ...s, status } : s,
  );
}

export function getStepLabel(step: PlanStep): string {
  const kindLabels: Record<string, string> = {
    RetrieveMore: '?? Research',
    ReadFile: '?? Read',
    CreateFile: '?? Create',
    EditFile: '✏️ Edit',
    RunCommand: '⚡ Run',
    Verify: '✅ Verify',
    Research: '?? Research',
    GenerateArtifact: '?? Generate',
    Task: '📋 Task',
    Stop: '⏹ Stop',
  };
  return `${kindLabels[step.kind] || '📋'} Step ${step.step_index}: ${step.description}`;
}
