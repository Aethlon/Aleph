export function relTime(ms?: number | string | null): string {
  if (!ms) return 'never';
  const ts = typeof ms === 'number' ? ms : Date.parse(String(ms));
  if (!Number.isFinite(ts) || ts <= 0) return 'never';
  const diff = Date.now() - ts;
  const abs = Math.abs(diff);
  if (abs < 60_000) return 'just now';
  if (abs < 3_600_000) return `${Math.floor(abs / 60_000)}m`;
  if (abs < 86_400_000) return `${Math.floor(abs / 3_600_000)}h`;
  return `${Math.floor(abs / 86_400_000)}d`;
}

export function shortDate(ms?: number | null): string {
  if (!ms || !Number.isFinite(ms)) return '';
  const d = new Date(ms);
  return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
}

export function shortName(path?: string | null): string {
  if (!path) return '';
  const clean = path.replace(/[\\/]+$/, '');
  return clean.split(/[\\/]/).pop() || clean;
}

export function shortDir(path?: string | null): string {
  if (!path) return '';
  const clean = path.replace(/[\\/]+$/, '');
  const parts = clean.split(/[\\/]+/).filter(Boolean);
  if (parts.length <= 3) return clean;
  return `…/${parts.slice(-2).join('/')}`;
}

export function formatBytes(bytes?: number): string {
  if (!bytes || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function greetingForHour(): string {
  const hour = new Date().getHours();
  if (hour < 12) return 'Good morning';
  if (hour < 17) return 'Good afternoon';
  return 'Good evening';
}

export function isActiveRunStatus(status?: string | null): boolean {
  const s = String(status || '').toLowerCase();
  return (
    s === 'running' ||
    s === 'queued' ||
    s === 'pending' ||
    s === 'busy' ||
    s === 'in_progress' ||
    s === 'starting' ||
    s === 'waiting'
  );
}

export function toolLabel(name: string, input?: Record<string, unknown>): string {
  const lower = (name || 'tool').toLowerCase();
  const args = input || {};
  const filePath = String(args.path || args.file || args.file_path || '');
  const shortFile = filePath ? filePath.split(/[\\/]/).slice(-2).join('/') : '';
  const command = String(args.command || args.cmd || args.script || '');
  const query = String(args.query || args.pattern || '');
  if (lower.includes('command') || lower === 'run' || lower === 'shell' || lower === 'terminal') {
    return command ? `Ran ${command}` : `Ran ${name}`;
  }
  if (lower.includes('read') || lower.includes('view')) {
    return shortFile ? `Read ${shortFile}` : `Read (${name})`;
  }
  if (lower.includes('search') || lower.includes('grep')) {
    return query ? `Searched "${query}"` : `Searched (${name})`;
  }
  if (lower.includes('edit') || lower.includes('write') || lower.includes('patch')) {
    return shortFile ? `Edited ${shortFile}` : `Edited (${name})`;
  }
  if (shortFile) return `${name} ${shortFile}`;
  return name;
}
