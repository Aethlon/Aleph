import { invoke } from '../transport';

export type EditorAiKind = 'explain' | 'refactor' | 'tests' | 'docs' | 'completion' | 'inline';

export interface EditorAiResult {
  text: string;
  model: string;
}

export function aiEditRun(args: {
  kind: EditorAiKind;
  prompt: string;
  code: string;
  language: string;
  path: string;
  provider?: string;
  model?: string;
}): Promise<EditorAiResult> {
  return invoke('ai_edit_run', {
    kind: args.kind,
    prompt: args.prompt,
    code: args.code,
    language: args.language,
    path: args.path,
    provider: args.provider || null,
    model: args.model || null,
  });
}
