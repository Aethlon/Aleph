import { invoke } from '../transport';

export type SkillSource = 'builtin' | 'user' | 'workspace';

export interface SkillInfo {
  name: string;
  description: string;
  user_invocable: boolean;
  file_path: string;
  builtin: boolean;
  /** Unique name when a workspace/user skill shadows a builtin. */
  base_name?: string;
  source?: SkillSource;
  trust?: string;
  /** Builtin name this skill collided with instead of replacing. */
  shadows?: string | null;
}

export async function listSkills(dir: string): Promise<SkillInfo[]> {
  return (await invoke<SkillInfo[] | null>('list_skills_cmd', { dir })) ?? [];
}

export async function reloadSkills(dir: string): Promise<SkillInfo[]> {
  return (await invoke<SkillInfo[] | null>('reload_skills_cmd', { sandboxRoot: dir })) ?? [];
}
