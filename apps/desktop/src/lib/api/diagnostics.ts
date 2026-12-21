import { invoke } from '../transport';

export interface Diagnostic {
  file_path: string;
  line: number;
  character: number;
  end_line: number;
  end_character: number;
  severity: 'Error' | 'Warning' | 'Info' | 'Hint';
  message: string;
  source: string;
  code: string | null;
}

export interface DiagnosticSummary {
  error_count: number;
  warning_count: number;
  info_count: number;
  hint_count: number;
}

export interface DiagnosticGroup {
  file_path: string;
  diagnostics: Diagnostic[];
}

export async function getDiagnosticsForFile(filePath: string): Promise<Diagnostic[]> {
  return invoke('diagnostics_get_for_file', { filePath });
}

export async function getDiagnosticSummary(): Promise<DiagnosticSummary> {
  return invoke('diagnostics_get_summary');
}

export async function clearDiagnostics(): Promise<void> {
  return invoke('diagnostics_clear');
}

export async function pushDiagnostics(filePath: string, diagnostics: Diagnostic[]): Promise<void> {
  return invoke('diagnostics_push', { filePath, diagnostics });
}

export async function getAllDiagnostics(): Promise<DiagnosticGroup[]> {
  return invoke('diagnostics_get_all');
}
