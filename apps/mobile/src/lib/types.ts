export interface HostProfile {
  id: string;
  label: string;
  baseUrl: string;
  scope: 'lan' | 'loopback' | 'tunnel';
  version?: string;
  lastConnectedAtMs?: number;
}

export interface Project {
  id: string;
  name: string;
  path: string;
  added_at: number;
  last_opened_at: number;
  trusted: boolean;
}

export interface ScmBranchItem {
  name: string;
  is_current?: boolean;
  isCurrent?: boolean;
  is_remote?: boolean;
  isRemote?: boolean;
}

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size?: number;
}

export interface FileReadResult {
  path: string;
  content: string;
  total_lines: number;
  truncated: boolean;
  size_bytes: number;
}

export interface ProviderInfo {
  provider: string;
  has_key: boolean;
  base_url?: string | null;
  model?: string | null;
  thinking_mode?: string | null;
  thinking_level?: string | null;
  availability?: string | null;
  availability_message?: string | null;
}

export interface ProviderModelInfo {
  id: string;
  name?: string | null;
  context?: number | null;
  supports_thinking?: boolean;
  thinking_levels?: string[] | null;
}

export interface RemoteServer {
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  auth_kind: string;
  project_dir?: string | null;
  via_server_id?: string | null;
  tags: string[];
  fingerprint?: string | null;
  status: string;
  last_error?: string | null;
  last_connected_ms?: number | null;
  has_credential: boolean;
}

export interface RemoteTestResult {
  ok: boolean;
  status: string;
  detail: string;
  fingerprint?: string | null;
  host_key_unverified: boolean;
  latency_ms?: number | null;
}

export interface SftpEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified_ms?: number | null;
}

export interface SftpFileText {
  path: string;
  content: string;
  size_bytes: number;
  truncated: boolean;
  binary: boolean;
}

export interface RemoteForward {
  id: string;
  server_id: string;
  bind_port: number;
  target_host: string;
  target_port: number;
}

export interface PortEntry {
  port: number;
  pid?: number | null;
  process_name?: string | null;
}

export interface DatabaseProfile {
  id: string;
  name: string;
  kind: string;
  path?: string;
  host?: string;
  port?: number;
  database?: string;
  readOnly?: boolean;
  hasPassword?: boolean;
}

export interface ScheduledTask {
  id: string;
  dir: string;
  name: string;
  prompt: string;
  trigger: 'interval' | 'daily' | 'on_chat' | 'manual' | string;
  interval_minutes: number;
  daily_time?: string | null;
  chat_pattern?: string | null;
  enabled: boolean;
  worktree: boolean;
  provider?: string | null;
  model?: string | null;
  next_run_at_ms?: number | null;
  last_run_at_ms?: number | null;
  last_status?: string | null;
  last_session_id?: string | null;
  run_count: number;
  agent: string;
}

export interface PrototypeInfo {
  id: string;
  name?: string;
  title?: string;
  description?: string;
  updated_at?: number;
}

export interface ComponentInfo {
  id: string;
  name?: string;
  title?: string;
  description?: string;
  framework?: string;
  updated_at?: number;
}

export interface ArtifactDetail {
  info: PrototypeInfo | ComponentInfo;
  html?: string;
  files?: { path: string; content: string }[];
  code?: string;
}

export interface McpServerDetail {
  name: string;
  connected?: boolean;
  alive?: boolean;
  transport?: string;
  tool_count?: number;
  error?: string | null;
}

export interface McpToolDetail {
  server: string;
  name: string;
  description?: string;
}

export interface McpSnapshot {
  servers: McpServerDetail[];
  tools: McpToolDetail[];
}

export interface SkillInfo {
  name: string;
  description?: string;
  source?: string;
  path?: string;
}

export interface RemoteThread {
  thread_id: string;
  project_dir: string;
  status: string;
  updated_at_ms: number;
  latest_prompt: string;
  session_count: number;
  session_ids: string[];
}

export interface ThreadToolPart {
  id?: string;
  call_id?: string;
  name: string;
  status?: string;
  arguments?: Record<string, unknown>;
  input?: Record<string, unknown>;
  output?: string;
  error?: string;
}

export interface ThreadMessage {
  role: 'user' | 'assistant' | 'system' | string;
  content: string;
  parts?: {
    reasoning?: string;
    tools?: ThreadToolPart[];
    notice_title?: string;
    notice_detail?: string;
  };
}

export interface ThreadRun {
  task_seq: number;
  session_id: string;
  thread_id: string;
  dir: string;
  worktree?: string | null;
  worktree_branch?: string | null;
  remote_server_id?: string | null;
  goal?: string;
  status: string;
  error?: string | null;
  plan_pending?: boolean;
  started_at_ms: number;
  ended_at_ms?: number | null;
  turns_used: number;
  summary?: string | null;
  messages: ThreadMessage[];
}

export interface ThreadWorktree {
  thread_id: string;
  project_dir: string;
  worktree_dir: string;
  branch: string;
  base_ref: string;
  base_sha: string;
  created_at_ms: number;
  exists: boolean;
}

export interface ThreadDetail {
  thread_id: string;
  project_dir: string;
  status: string;
  latest_prompt: string;
  session_ids: string[];
  worktree?: ThreadWorktree | null;
  remote_server_id?: string | null;
  runs: ThreadRun[];
  files_changed: { path: string; action: string }[];
}

export interface ThreadDiffFile {
  path: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed' | 'copied' | string;
  additions?: number;
  deletions?: number;
}

export interface ThreadDiff {
  thread_id: string;
  branch?: string;
  base_ref?: string;
  files: ThreadDiffFile[];
}

export interface ThreadDiffPatch {
  path: string;
  patch: string;
}

export interface ThreadCheckpoint {
  id: string;
  thread_id: string;
  label: string;
  created_at_ms: number;
  commit_sha?: string;
}

export interface PendingApproval {
  approval_id: string;
  session_id: string;
  tool: string;
  resource?: string;
  risk?: string;
  reason?: string;
  sentence?: string;
  preview?: string | null;
}

export interface PendingPlan {
  id?: string;
  goal?: string;
  tasks?: { title?: string; goal?: string; description?: string }[];
}

export interface PendingQuestionItem {
  question: string;
  options?: string[];
  multiSelect?: boolean;
  allow_other?: boolean;
}

export interface PendingQuestion {
  question_id?: string;
  header?: string;
  allow_other?: boolean;
  questions: PendingQuestionItem[];
}

export interface QueueItem {
  id: string;
  dir: string;
  thread_id?: string;
  prompt: string;
  queued_at_ms?: number;
}

export interface SupervisionTask {
  id: string;
  project_dir: string;
  title: string;
  description: string;
  status: string;
  kind?: string;
  created_at_ms?: number;
}

export interface SupervisionGate {
  id: string;
  task_id: string;
  title: string;
  reason: string;
  status: 'pending' | 'approved' | 'denied' | string;
  created_at_ms?: number;
}

export interface SupervisionBoard {
  tasks: SupervisionTask[];
  dispatches: { id: string; task_id: string; status: string; thread_id?: string }[];
  messages: { id: string; task_id: string; kind?: string; body: string; created_at_ms?: number }[];
  gates: SupervisionGate[];
}

export interface SharedMemoryEntry {
  id: string;
  scope: string;
  title: string;
  body: string;
  source_project_path?: string;
  tags?: string[];
  updated_at?: number;
}

export interface HostBootstrap {
  version: string;
  projects: Project[];
  providers: ProviderInfo[];
  devices: RemoteServer[];
  forwards: RemoteForward[];
  ports: PortEntry[];
  databases: DatabaseProfile[];
  schedules: ScheduledTask[];
  mcp: McpSnapshot;
  threads_count: number;
  queue_count: number;
}

export interface AttachmentDraft {
  path: string;
  filename: string;
  media_type: string;
  size_bytes?: number;
}
