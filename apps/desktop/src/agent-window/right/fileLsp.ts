import type { AgentLspSymbol } from '../../lib/api/agentLsp';

/** LSP `SymbolKind` numbers used by the backend. */
const SYMBOL_KINDS: Record<number, string> = {
  1: 'File',
  2: 'Module',
  3: 'Namespace',
  4: 'Package',
  5: 'Class',
  6: 'Method',
  7: 'Property',
  8: 'Field',
  9: 'Constructor',
  10: 'Enum',
  11: 'Interface',
  12: 'Function',
  13: 'Variable',
  14: 'Constant',
  15: 'String',
  16: 'Number',
  17: 'Boolean',
  18: 'Array',
  19: 'Object',
  20: 'Key',
  21: 'Null',
  22: 'Enum member',
  23: 'Struct',
  24: 'Event',
  25: 'Operator',
  26: 'Type parameter',
};

export function symbolKindLabel(kind: number): string {
  return SYMBOL_KINDS[kind] ?? 'Symbol';
}

function isAbsolutePath(path: string): boolean {
  return /^([a-zA-Z]:[\\/]|\\\\|\/)/.test(path);
}

function normalizeSlashes(path: string): string {
  return path.replace(/\\/g, '/');
}

/** Resolve `.`/`..` segments without touching the filesystem. */
function resolveSegments(path: string): string {
  const slashed = normalizeSlashes(path);
  const drive = /^([a-zA-Z]:)(?=\/|$)/.exec(slashed)?.[1] ?? '';
  let rest = drive ? slashed.slice(drive.length) : slashed;
  const absolute = rest.startsWith('/');
  if (drive && !rest) rest = '/';

  const parts: string[] = [];
  for (const part of rest.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      parts.pop();
      continue;
    }
    parts.push(part);
  }

  const joined = parts.join('/');
  if (drive) return `${drive}/${joined}`.replace(/\/$/, '') || `${drive}/`;
  if (absolute) return `/${joined}`.replace(/\/$/, '') || '/';
  return joined;
}

export function normalizeScopePath(path: string): string {
  return resolveSegments(path);
}

/**
 * The backend refuses any path outside `sandboxRoot`. This is the same check on
 * the UI side so the panel can explain the refusal without a request and without
 * pretending a sibling checkout is in scope.
 */
export function isPathInsideRoot(root: string, candidate: string): boolean {
  if (!root.trim() || !candidate.trim()) return false;
  const rootPath = normalizeScopePath(root);
  const target = normalizeScopePath(isAbsolutePath(candidate) ? candidate : `${root}/${candidate}`);
  const caseInsensitive = /^[a-zA-Z]:/.test(rootPath) || rootPath.startsWith('//');
  const a = caseInsensitive ? rootPath.toLowerCase() : rootPath;
  const b = caseInsensitive ? target.toLowerCase() : target;
  if (!a || a === '/') return b.startsWith('/');
  return b === a || b.startsWith(`${a}/`);
}

export interface FlatSymbol {
  symbol: AgentLspSymbol;
  depth: number;
}

/** Flatten the symbol tree for a compact, scrollable list. */
export function flattenSymbols(
  symbols: AgentLspSymbol[],
  depth = 0,
  out: FlatSymbol[] = [],
  limit = 400,
): FlatSymbol[] {
  for (const symbol of symbols) {
    if (out.length >= limit) break;
    out.push({ symbol, depth });
    if (symbol.children?.length && depth < 12) {
      flattenSymbols(symbol.children, depth + 1, out, limit);
    }
  }
  return out;
}

export type DiagnosticTone = 'error' | 'warning' | 'info' | 'hint';

export function diagnosticTone(severity: string): DiagnosticTone {
  switch (severity.toLowerCase()) {
    case 'error':
      return 'error';
    case 'warning':
      return 'warning';
    case 'hint':
      return 'hint';
    default:
      return 'info';
  }
}
