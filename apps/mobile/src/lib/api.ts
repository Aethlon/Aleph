import type {
  ArtifactDetail,
  AttachmentDraft,
  ComponentInfo,
  DatabaseProfile,
  FileEntry,
  FileReadResult,
  HostBootstrap,
  McpSnapshot,
  PendingApproval,
  PendingPlan,
  PendingQuestion,
  PortEntry,
  Project,
  PrototypeInfo,
  ProviderInfo,
  ProviderModelInfo,
  QueueItem,
  RemoteForward,
  RemoteServer,
  RemoteTestResult,
  RemoteThread,
  ScheduledTask,
  ScmBranchItem,
  SftpEntry,
  SftpFileText,
  SharedMemoryEntry,
  SkillInfo,
  SupervisionBoard,
  ThreadCheckpoint,
  ThreadDetail,
  ThreadDiff,
  ThreadDiffPatch,
  ThreadWorktree,
} from './types';

export class ApiError extends Error {
  readonly status: number;
  readonly code?: string;
  constructor(status: number, message: string, code?: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export interface HostConn {
  baseUrl: string;
  token: string;
}

async function request<T>(
  conn: HostConn,
  path: string,
  init: RequestInit & { timeoutMs?: number } = {},
): Promise<T> {
  const url = `${conn.baseUrl.replace(/\/+$/, '')}${path}`;
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), init.timeoutMs ?? 15_000);
  try {
    const res = await fetch(url, {
      ...init,
      signal: controller.signal,
      headers: {
        ...(init.headers || {}),
        authorization: `Bearer ${conn.token}`,
      },
    });
    const text = await res.text();
    let body: unknown = null;
    if (text) {
      try {
        body = JSON.parse(text);
      } catch {
        body = text;
      }
    }
    if (!res.ok) {
      const obj = body && typeof body === 'object' ? (body as { error?: string; code?: string }) : null;
      throw new ApiError(res.status, obj?.error || `HTTP ${res.status}`, obj?.code);
    }
    return body as T;
  } catch (err) {
    if (err instanceof ApiError) throw err;
    if ((err as Error)?.name === 'AbortError') {
      throw new ApiError(0, 'Connection timed out reaching Aleph Desktop');
    }
    throw new ApiError(0, 'Cannot reach Aleph Desktop — check your network or tunnel');
  } finally {
    clearTimeout(timeout);
  }
}

export async function probeHost(baseUrl: string, token: string): Promise<{ ok: boolean; version?: string; error?: string }> {
  try {
    const data = await request<{ ok: boolean; version?: string }>(
      { baseUrl, token },
      '/api/v1/status',
      { timeoutMs: 8000 },
    );
    return { ok: Boolean(data?.ok), version: data?.version };
  } catch (err) {
    if (err instanceof ApiError && err.status === 401) {
      return { ok: false, error: 'Pairing token was rejected or revoked.' };
    }
    return { ok: false, error: err instanceof Error ? err.message : 'Unable to connect' };
  }
}

export const HaruApi = {
  bootstrap: (conn: HostConn) => request<HostBootstrap>(conn, '/api/v1/bootstrap'),
  status: (conn: HostConn) =>
    request<{ ok: boolean; version: string; threads: number; runs: number; queue: number }>(
      conn,
      '/api/v1/status',
    ),

  projects: (conn: HostConn) => request<{ projects: Project[] }>(conn, '/api/v1/projects'),
  addProject: (conn: HostConn, path: string, trusted = false) =>
    request<Project>(conn, '/api/v1/projects', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ path, trusted }),
    }),
  projectBranches: (conn: HostConn, dir: string) =>
    request<{ branches: ScmBranchItem[] }>(conn, `/api/v1/projects/branches?dir=${encodeURIComponent(dir)}`),
  listFiles: (conn: HostConn, dir: string, path = '.') =>
    request<{ entries: FileEntry[] }>(
      conn,
      `/api/v1/files/list?dir=${encodeURIComponent(dir)}&path=${encodeURIComponent(path)}`,
    ),
  readFile: (conn: HostConn, dir: string, path: string, maxLines = 800) =>
    request<FileReadResult>(
      conn,
      `/api/v1/files/read?dir=${encodeURIComponent(dir)}&path=${encodeURIComponent(path)}&max_lines=${maxLines}`,
    ),

  providers: (conn: HostConn) => request<{ providers: ProviderInfo[] }>(conn, '/api/v1/providers'),
  providerModels: (conn: HostConn, provider: string) =>
    request<{ models: ProviderModelInfo[]; source: string; error?: string | null }>(
      conn,
      `/api/v1/providers/${encodeURIComponent(provider)}/models`,
    ),

  devices: (conn: HostConn, projectDir?: string) =>
    request<{
      servers: RemoteServer[];
      forwards: RemoteForward[];
      ports: PortEntry[];
      databases: DatabaseProfile[];
    }>(conn, projectDir ? `/api/v1/devices?project_dir=${encodeURIComponent(projectDir)}` : '/api/v1/devices'),
  testDevice: (conn: HostConn, serverId: string) =>
    request<RemoteTestResult>(conn, `/api/v1/devices/${encodeURIComponent(serverId)}/test`, {
      method: 'POST',
      timeoutMs: 25_000,
    }),
  sftpList: (conn: HostConn, serverId: string, path = '.') =>
    request<{ entries: SftpEntry[] }>(
      conn,
      `/api/v1/devices/${encodeURIComponent(serverId)}/sftp?path=${encodeURIComponent(path)}`,
      { timeoutMs: 25_000 },
    ),
  sftpRead: (conn: HostConn, serverId: string, path: string) =>
    request<SftpFileText>(
      conn,
      `/api/v1/devices/${encodeURIComponent(serverId)}/sftp/read?path=${encodeURIComponent(path)}`,
      { timeoutMs: 30_000 },
    ),

  threads: (conn: HostConn) => request<{ threads: RemoteThread[] }>(conn, '/api/v1/threads'),
  thread: (conn: HostConn, threadId: string) =>
    request<ThreadDetail>(conn, `/api/v1/threads/${encodeURIComponent(threadId)}`),
  deleteThread: (conn: HostConn, threadId: string, dir?: string) =>
    request<{ deleted?: boolean }>(
      conn,
      `/api/v1/threads/${encodeURIComponent(threadId)}${dir ? `?dir=${encodeURIComponent(dir)}` : ''}`,
      { method: 'DELETE' },
    ),

  startRun: (
    conn: HostConn,
    body: {
      dir: string;
      prompt: string;
      thread_id?: string;
      worktree?: string;
      create_worktree?: boolean;
      base_ref?: string;
      remote_server_id?: string | null;
      provider?: string | null;
      model?: string | null;
      thinking_level?: string | null;
      thinking_mode?: string | null;
      mode?: 'plan' | 'work' | 'build' | string;
      skills?: string[];
      attachments?: { path: string; media_type?: string }[];
      fresh?: boolean;
      auto_approve_plan?: boolean;
    },
  ) =>
    request<{ session_id: string; thread_id?: string }>(conn, '/api/v1/runs', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    }),

  abortRun: (conn: HostConn, sessionId: string) =>
    request<{ aborted: boolean }>(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/abort`, {
      method: 'POST',
    }),
  steerRun: (conn: HostConn, sessionId: string, message: string) =>
    request<{ steered: boolean; status: string; reason?: string }>(
      conn,
      `/api/v1/runs/${encodeURIComponent(sessionId)}/steer`,
      {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ message }),
      },
    ),

  pendingGates: (conn: HostConn, sessionId: string) =>
    request<{
      session_id: string;
      approvals: PendingApproval[];
      plan?: PendingPlan | null;
      aborted?: boolean;
      terminal?: boolean;
    }>(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/pending`),
  resolveApproval: (conn: HostConn, sessionId: string, approvalId: string, approved: boolean) =>
    request(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/approvals/${encodeURIComponent(approvalId)}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ approved }),
    }),
  approvePlan: (conn: HostConn, sessionId: string) =>
    request(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/approve-plan`, { method: 'POST' }),
  rejectPlan: (conn: HostConn, sessionId: string) =>
    request(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/reject-plan`, { method: 'POST' }),
  pendingQuestion: (conn: HostConn, sessionId: string) =>
    request<PendingQuestion>(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/question`),
  answerQuestion: (
    conn: HostConn,
    sessionId: string,
    payload: { answer: string; question_id?: string; provider?: string; model?: string },
  ) =>
    request(conn, `/api/v1/runs/${encodeURIComponent(sessionId)}/answer`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    }),

  threadDiff: (conn: HostConn, threadId: string) =>
    request<ThreadDiff>(conn, `/api/v1/threads/${encodeURIComponent(threadId)}/diff`),
  threadDiffFile: (conn: HostConn, threadId: string, path: string) =>
    request<ThreadDiffPatch>(
      conn,
      `/api/v1/threads/${encodeURIComponent(threadId)}/diff/file?path=${encodeURIComponent(path)}`,
    ),
  runChecks: (conn: HostConn, threadId: string, dir?: string, profile: 'build' | 'test' | 'full' = 'build') =>
    request<{ ok: boolean; summary?: string; steps?: { name: string; ok: boolean; output?: string }[] }>(
      conn,
      `/api/v1/threads/${encodeURIComponent(threadId)}/checks`,
      {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ dir, profile }),
        timeoutMs: 60_000,
      },
    ),
  checkpoints: (conn: HostConn, threadId: string) =>
    request<{ checkpoints: ThreadCheckpoint[] }>(
      conn,
      `/api/v1/threads/${encodeURIComponent(threadId)}/checkpoints`,
    ),
  createCheckpoint: (conn: HostConn, threadId: string, label?: string) =>
    request<ThreadCheckpoint>(
      conn,
      `/api/v1/threads/${encodeURIComponent(threadId)}/checkpoints`,
      {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ label }),
      },
    ),
  restoreCheckpoint: (conn: HostConn, checkpointId: string) =>
    request(conn, `/api/v1/checkpoints/${encodeURIComponent(checkpointId)}/restore`, {
      method: 'POST',
    }),
  worktrees: (conn: HostConn, dir?: string) =>
    request<{ worktrees: ThreadWorktree[] }>(
      conn,
      dir ? `/api/v1/worktrees?dir=${encodeURIComponent(dir)}` : '/api/v1/worktrees',
    ),

  queue: (conn: HostConn) => request<{ queue: QueueItem[] }>(conn, '/api/v1/queue'),
  cancelQueue: (conn: HostConn, id: string) =>
    request(conn, `/api/v1/queue/${encodeURIComponent(id)}/cancel`, { method: 'POST' }),

  schedules: (conn: HostConn, dir?: string) =>
    request<{ schedules: ScheduledTask[] }>(
      conn,
      dir ? `/api/v1/schedules?dir=${encodeURIComponent(dir)}` : '/api/v1/schedules',
    ),
  toggleSchedule: (conn: HostConn, id: string, enabled: boolean) =>
    request<ScheduledTask>(conn, `/api/v1/schedules/${encodeURIComponent(id)}/toggle`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ enabled }),
    }),
  runSchedule: (conn: HostConn, id: string) =>
    request<ScheduledTask>(conn, `/api/v1/schedules/${encodeURIComponent(id)}/run`, {
      method: 'POST',
    }),

  artifacts: (conn: HostConn, dir: string) =>
    request<{ prototypes: PrototypeInfo[]; components: ComponentInfo[] }>(
      conn,
      `/api/v1/artifacts?dir=${encodeURIComponent(dir)}`,
    ),
  artifactDetail: (conn: HostConn, kind: 'prototype' | 'component', id: string, dir: string) =>
    request<ArtifactDetail>(
      conn,
      `/api/v1/artifacts/${encodeURIComponent(kind)}/${encodeURIComponent(id)}?dir=${encodeURIComponent(dir)}`,
    ),

  skills: (conn: HostConn, dir: string) =>
    request<{ skills: SkillInfo[] }>(conn, `/api/v1/skills?dir=${encodeURIComponent(dir)}`),
  mcp: (conn: HostConn) => request<McpSnapshot>(conn, '/api/v1/mcp'),

  supervision: (conn: HostConn, projectDir?: string) =>
    request<SupervisionBoard>(
      conn,
      projectDir ? `/api/v1/supervision?project_dir=${encodeURIComponent(projectDir)}` : '/api/v1/supervision',
    ),
  pauseWorker: (conn: HostConn, taskId: string) =>
    request(conn, `/api/v1/supervision/tasks/${encodeURIComponent(taskId)}/pause`, { method: 'POST' }),
  resumeWorker: (conn: HostConn, taskId: string) =>
    request(conn, `/api/v1/supervision/tasks/${encodeURIComponent(taskId)}/resume`, { method: 'POST' }),
  resolveSupervisionGate: (conn: HostConn, gateId: string, approved: boolean, note?: string) =>
    request(conn, `/api/v1/supervision/gates/${encodeURIComponent(gateId)}/resolve`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ approved, note }),
    }),

  sharedMemory: (conn: HostConn, query = '', limit = 20) =>
    request<SharedMemoryEntry[]>(
      conn,
      `/api/v1/memory/shared?query=${encodeURIComponent(query)}&limit=${limit}`,
    ),

  importAttachment: (
    conn: HostConn,
    body: { dir: string; filename: string; media_type: string; data_base64: string },
  ) =>
    request<AttachmentDraft>(conn, '/api/v1/attachments/import', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
      timeoutMs: 30_000,
    }),

  dictate: (conn: HostConn, audioBase64: string, format: 'wav' | 'webm' | 'ogg' | 'mp4' = 'wav', sampleRate = 16000) =>
    request<{ text: string; engine: string; duration_ms: number }>(conn, '/api/v1/dictate', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ audio: audioBase64, format, sample_rate: sampleRate }),
      timeoutMs: 30_000,
    }),
};
