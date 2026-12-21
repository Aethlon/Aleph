/** Shared Aleph UI contracts. These types are the wire shape used by both the
 *  desktop Tauri/Cloud transports and the web dashboard. */

export type CitationSource = {
  url: string;
  title?: string;
};

export type ThreadStatus =
  | "idle"
  | "queued"
  | "running"
  | "waiting_approval"
  | "completed"
  | "failed"
  | "cancelled"
  | "interrupted"
  | (string & {});

export type ThreadSummary = {
  id: string;
  title: string;
  status: ThreadStatus;
  mode?: string;
  bot_id?: string | null;
  pr_number?: number | null;
  repo_full_name?: string | null;
  executor?: "cloud" | "desktop" | string;
  last_activity_at?: string;
  updated_at?: string;
};

export type ThreadMessage = {
  id: string;
  role: "user" | "assistant" | "system" | "tool" | string;
  content: string;
  parts?: Record<string, unknown>;
  sources?: CitationSource[];
  created_at: string;
  run_id?: string | null;
};

export type RunStatus =
  | "queued"
  | "running"
  | "waiting_approval"
  | "completed"
  | "failed"
  | "cancelled"
  | "interrupted"
  | (string & {});

export type RunSummary = {
  id: string;
  thread_id: string;
  bot_id?: string | null;
  status: RunStatus;
  executor?: string;
  started_at?: string | null;
  ended_at?: string | null;
  turns_used?: number;
  cost_usd?: number;
  error?: string | null;
  created_at: string;
};

export type RunEvent = {
  id: number | string;
  run_id: string;
  seq: number;
  kind: string;
  payload: Record<string, unknown>;
  created_at: string;
};

export type BotSummary = {
  id: string;
  name: string;
  persona?: string;
  kind?: string;
  avatar?: string;
  provider?: string | null;
  model?: string | null;
  enabled?: boolean;
};

export type ApprovalSummary = {
  id: string;
  run_id?: string | null;
  thread_id?: string | null;
  kind: string;
  payload: Record<string, unknown>;
  status: "pending" | "approved" | "denied" | "expired" | string;
  created_at: string;
};

export type ThreadDetail = {
  thread: ThreadSummary;
  messages: ThreadMessage[];
  runs: RunSummary[];
  approvals?: ApprovalSummary[];
};
