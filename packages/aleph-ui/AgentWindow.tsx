"use client";

import * as React from "react";
import { Markdown, SourcesList } from "./citations";
import type {
  ApprovalSummary,
  BotSummary,
  CitationSource,
  RunEvent,
  RunSummary,
  ThreadDetail,
  ThreadMessage,
  ThreadSummary,
} from "./types";
import "./aleph-ui.css";

function relTime(value: string | null | undefined): string {
  if (!value) return "";
  const ts = Date.parse(value);
  if (!Number.isFinite(ts)) return "";
  const diff = Date.now() - ts;
  if (diff < 60_000) return "now";
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)}m`;
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)}h`;
  return `${Math.floor(diff / 86_400_000)}d`;
}

function statusLabel(status: string | undefined): string {
  return (status || "idle").replace(/_/g, " ");
}

function MarkIcon({ name }: { name: "plus" | "send" | "stop" | "source" | "crew" | "check" | "x" | "file" | "panel" }) {
  const paths: Record<string, React.ReactNode> = {
    panel: <path d="M2.5 3.5h11v9h-11zM10 3.5v9" />,
    plus: <path d="M8 3v10M3 8h10" />,
    send: <path d="M2.5 8 13.5 2.5 10 13.5 7.5 9.2 2.5 8Z" />,
    stop: <rect x="4" y="4" width="8" height="8" rx="1" />,
    source: <path d="M6.5 9.5 9.5 6.5M5 7 3.5 8.5a2.1 2.1 0 0 0 3 3L8 10M11 9l1.5-1.5a2.1 2.1 0 0 0-3-3L8 6" />,
    crew: <path d="M5 7a2 2 0 1 0 0-4 2 2 0 0 0 0 4Zm6 0a2 2 0 1 0 0-4 2 2 0 0 0 0 4ZM2 13c0-2 1.3-3.2 3-3.2S8 11 8 13M8.5 13c0-1.7 1.1-2.7 2.5-2.7s3 1 3 2.7" />,
    check: <path d="m3 8.5 3 3 7-7" />,
    x: <path d="m4 4 8 8M12 4l-8 8" />,
    file: <path d="M4 2h5l3 3v9H4V2Zm5 0v3h3" />,
  };
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {paths[name]}
    </svg>
  );
}

export type AgentWindowProps = {
  orgName?: string;
  threads: ThreadSummary[];
  activeThreadId: string | null;
  activeThread: ThreadDetail | null;
  bots: BotSummary[];
  selectedBotId: string | null;
  loading?: boolean;
  sending?: boolean;
  liveEvents?: RunEvent[];
  onSelectThread: (id: string) => void;
  onCreateThread: () => void;
  onSelectBot: (id: string) => void;
  onSendMessage: (content: string) => void | Promise<void>;
  onCancelRun?: (runId: string) => void | Promise<void>;
  onDecideApproval?: (id: string, decision: "approved" | "denied") => void | Promise<void>;
  onOpenSourceControl?: () => void;
  headLeading?: React.ReactNode;
  className?: string;
};

function messageSources(message: ThreadMessage): CitationSource[] {
  if (Array.isArray(message.sources) && message.sources.length > 0) return message.sources;
  const out: CitationSource[] = [];
  const seen = new Set<string>();
  const pattern = /\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(message.content)) !== null) {
    const url = match[2];
    if (seen.has(url)) continue;
    seen.add(url);
    out.push({ url, title: /^\d+$/.test(match[1]) ? undefined : match[1] });
    if (out.length >= 12) break;
  }
  return out;
}

function RunActivity({
  run,
  liveEvents,
}: {
  run: RunSummary;
  liveEvents: RunEvent[];
}) {
  const latest = [...liveEvents]
    .filter((event) => event.run_id === run.id)
    .sort((a, b) => a.seq - b.seq)
    .slice(-1)[0];
  const stage =
    latest && typeof latest.payload === "object"
      ? String(
          (latest.payload as Record<string, unknown>).message ??
            (latest.payload as Record<string, unknown>).stage ??
            latest.kind,
        )
      : run.status === "queued"
        ? "Queued for a cloud runner"
        : "Working on the task";
  const active = ["queued", "running", "waiting_approval"].includes(run.status);
  return (
    <div className={`aleph-run-activity${active ? " is-active" : ""}`} data-status={run.status}>
      <span className="aleph-run-dot" aria-hidden="true" />
      <div className="aleph-run-copy">
        <strong>{active ? "Cloud agent" : `Run ${statusLabel(run.status)}`}</strong>
        <span>
          {stage}
          {run.started_at ? ` · ${relTime(run.started_at)}` : ""}
        </span>
      </div>
    </div>
  );
}

export function AgentWindow({
  orgName = "Personal workspace",
  threads,
  activeThreadId,
  activeThread,
  bots,
  selectedBotId,
  loading = false,
  sending = false,
  liveEvents = [],
  onSelectThread,
  onCreateThread,
  onSelectBot,
  onSendMessage,
  onCancelRun,
  onDecideApproval,
  onOpenSourceControl,
  headLeading,
  className,
}: AgentWindowProps) {
  const [draft, setDraft] = React.useState("");
  const [showDetails, setShowDetails] = React.useState(false);
  const threadRef = React.useRef<HTMLDivElement | null>(null);
  const composerRef = React.useRef<HTMLTextAreaElement | null>(null);
  const thread = activeThread?.thread ?? threads.find((item) => item.id === activeThreadId) ?? null;
  const messages = React.useMemo(() => activeThread?.messages ?? [], [activeThread]);
  const runs = activeThread?.runs ?? [];
  const activeRun = runs.find((run) => ["queued", "running", "waiting_approval"].includes(run.status));
  const approvals = (activeThread?.approvals ?? []).filter((approval) => approval.status === "pending");
  const bot = bots.find((item) => item.id === (selectedBotId || thread?.bot_id)) ?? bots[0] ?? null;
  const busy = sending || Boolean(activeRun);

  React.useEffect(() => {
    const el = threadRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages.length, activeRun?.id, liveEvents.length]);

  // Focus the composer when starting a new chat so the user can describe the task right away.
  React.useEffect(() => {
    if (!activeThreadId) composerRef.current?.focus();
  }, [activeThreadId]);

  const submit = () => {
    const text = draft.trim();
    if (!text || busy) return;
    setDraft("");
    void onSendMessage(text);
  };

  const latestSummary = React.useMemo(() => {
    for (let i = messages.length - 1; i >= 0; i -= 1) {
      const parts = messages[i].parts;
      const summary =
        parts && typeof parts === "object"
          ? (parts as Record<string, unknown>).summary
          : null;
      if (summary && typeof summary === "object") {
        return summary as {
          title?: string;
          summary?: string;
          status?: string;
          files_changed?: number;
          insertions?: number;
          deletions?: number;
          verification?: { status?: string; command?: string | null } | null;
          checkpoint?: string | null;
          turns?: number;
          crew?: string | null;
        };
      }
    }
    return null;
  }, [messages]);

  const latestSources = React.useMemo(() => {
    const list = activeThread?.messages ?? [];
    for (let i = list.length - 1; i >= 0; i -= 1) {
      if (list[i].role !== "user") {
        const sources = messageSources(list[i]);
        if (sources.length > 0) return sources;
      }
    }
    return [];
  }, [activeThread?.messages]);

  return (
    <div className={`aleph-ui-root${showDetails ? " has-details" : ""}${className ? ` ${className}` : ""}`}>
      <aside className="aleph-ui-rail" aria-label="Aleph workspace">
        <div className="aleph-ui-org">
          <span className="aleph-ui-mark" aria-hidden="true">A</span>
          <div>
            <strong>Aleph</strong>
            <span>{orgName}</span>
          </div>
        </div>
        <button type="button" className="aleph-ui-new" onClick={onCreateThread}>
          <MarkIcon name="plus" />
          New thread
        </button>

        <div className="aleph-ui-rail-section">
          <span className="aleph-ui-label">Threads</span>
          <div className="aleph-ui-thread-list" role="list">
            {threads.length === 0 ? (
              <p className="aleph-ui-muted">No threads yet.</p>
            ) : (
              threads.map((item) => {
                const selected = item.id === activeThreadId;
                const running = ["queued", "running", "waiting_approval"].includes(item.status);
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="listitem"
                    className={`aleph-ui-thread${selected ? " is-selected" : ""}`}
                    aria-current={selected ? "true" : undefined}
                    onClick={() => onSelectThread(item.id)}
                  >
                    <span className="aleph-ui-thread-dot" data-running={running || undefined} aria-hidden="true" />
                    <span className="aleph-ui-thread-copy">
                      <strong>{item.title || "New thread"}</strong>
                      <span>
                        {statusLabel(item.status)}
                        {item.repo_full_name ? ` · ${item.repo_full_name}` : ""}
                        {item.pr_number ? ` #${item.pr_number}` : ""}
                      </span>
                    </span>
                    <span className="aleph-ui-time">{relTime(item.last_activity_at ?? item.updated_at)}</span>
                  </button>
                );
              })
            )}
          </div>
        </div>

        <div className="aleph-ui-rail-section">
          <span className="aleph-ui-label">Crew</span>
          <div className="aleph-ui-crew-list">
            {bots.length === 0 ? (
              <p className="aleph-ui-muted">No Crew synced yet.</p>
            ) : (
              bots.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`aleph-ui-crew${item.id === bot?.id ? " is-selected" : ""}`}
                  onClick={() => onSelectBot(item.id)}
                >
                  <span className="aleph-ui-avatar" aria-hidden="true">
                    {item.name.slice(0, 1).toUpperCase()}
                  </span>
                  <span className="aleph-ui-crew-copy">
                    <strong>{item.name}</strong>
                    <span>{[item.provider, item.model].filter(Boolean).join(" · ") || item.kind || "Crew"}</span>
                  </span>
                </button>
              ))
            )}
          </div>
        </div>

        {onOpenSourceControl && (
          <button type="button" className="aleph-ui-rail-link" onClick={onOpenSourceControl}>
            <MarkIcon name="source" />
            Source Control
          </button>
        )}
      </aside>

      <main className="aleph-ui-main">
        <header className="aleph-ui-head">
          {headLeading}
          <div className="aleph-ui-head-copy">
            <h1>{thread?.title || "New thread"}</h1>
            <span>
              {bot ? bot.name : "Crew"}
              {thread?.executor ? ` · ${thread.executor}` : ""}
              {thread?.status ? ` · ${statusLabel(thread.status)}` : ""}
            </span>
          </div>
          <div className="aleph-ui-head-actions">
            {activeRun && onCancelRun && (
              <button type="button" className="aleph-ui-stop" onClick={() => void onCancelRun(activeRun.id)}>
                <MarkIcon name="stop" />
                Stop
              </button>
            )}
            <button
              type="button"
              className="aleph-ui-head-btn"
              aria-label="New thread"
              title="New thread"
              onClick={onCreateThread}
            >
              <MarkIcon name="plus" />
              New thread
            </button>
            <button
              type="button"
              className={`aleph-ui-details-toggle${showDetails ? " is-active" : ""}`}
              aria-expanded={showDetails}
              aria-controls="aleph-ui-details"
              aria-label={showDetails ? "Hide thread details" : "Show thread details"}
              title="Thread details"
              onClick={() => setShowDetails((value) => !value)}
            >
              <MarkIcon name="panel" />
              Details
            </button>
          </div>
        </header>

        <div className="aleph-ui-thread" ref={threadRef}>
          {loading ? (
            <div className="aleph-ui-empty" role="status">Loading thread…</div>
          ) : !activeThread ? (
            <div className="aleph-ui-empty">
              <span className="aleph-ui-empty-icon" aria-hidden="true">
                <MarkIcon name="crew" />
              </span>
              <strong>What should {bot?.name || "Crew"} do?</strong>
              <span>Describe the task below — it runs in the cloud and the full transcript is saved to your workspace.</span>
              {bots.length > 1 && onSelectBot && (
                <div className="aleph-ui-crew-pick" role="group" aria-label="Choose Crew">
                  {bots.map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      className={`aleph-ui-crew-pick-item${item.id === (selectedBotId || bot?.id) ? " is-selected" : ""}`}
                      aria-pressed={item.id === (selectedBotId || bot?.id)}
                      onClick={() => onSelectBot(item.id)}
                    >
                      {item.name}
                    </button>
                  ))}
                </div>
              )}
            </div>
          ) : (
            <>
              {messages.length === 0 && !activeRun && (
                <div className="aleph-ui-empty">
                  <span className="aleph-ui-empty-icon" aria-hidden="true">
                    <MarkIcon name="crew" />
                  </span>
                  <strong>Start a conversation with {bot?.name || "Crew"}</strong>
                  <span>Ask for a change, a review or a pull request.</span>
                </div>
              )}
              <ol className="aleph-ui-messages">
                {messages.map((message) => {
                  const own = message.role === "user";
                  if (message.role === "system" || message.role === "tool") {
                    return (
                      <li key={message.id} className="aleph-ui-system">
                        {message.content}
                      </li>
                    );
                  }
                  const sources = messageSources(message);
                  return (
                    <li key={message.id} className={`aleph-ui-message${own ? " is-own" : ""}`}>
                      {!own && (
                        <span className="aleph-ui-avatar" aria-hidden="true">
                          {(bot?.name || "A").slice(0, 1).toUpperCase()}
                        </span>
                      )}
                      <div className="aleph-ui-bubble-stack">
                        <div className="aleph-ui-meta">
                          <strong>{own ? "You" : bot?.name || "Crew"}</strong>
                          <span>{relTime(message.created_at)}</span>
                        </div>
                        <div className={`aleph-ui-bubble${own ? "" : " is-markdown"}`}>
                          {own ? <p>{message.content}</p> : <Markdown sources={sources}>{message.content}</Markdown>}
                        </div>
                        {!own && sources.length > 0 && <SourcesList sources={sources} />}
                      </div>
                    </li>
                  );
                })}
              </ol>
              {activeRun && <RunActivity run={activeRun} liveEvents={liveEvents} />}
              {approvals.map((approval) => (
                <ApprovalCard
                  key={approval.id}
                  approval={approval}
                  onDecide={onDecideApproval}
                />
              ))}
            </>
          )}
        </div>

        <footer className="aleph-ui-composer-wrap">
          {activeRun && (
            <div className="aleph-ui-run-bar" role="status" aria-live="polite">
              <span className="aleph-ui-pulse" aria-hidden="true" />
              <span>{statusLabel(activeRun.status)} · {activeRun.executor || "cloud"}</span>
            </div>
          )}
          <div className="aleph-ui-composer">
            <textarea
              ref={composerRef}
              aria-label={`Message ${bot?.name || "Crew"}`}
              placeholder={
                activeRun
                  ? `${bot?.name || "Crew"} is working…`
                  : !activeThreadId
                    ? `Describe what you want ${bot?.name || "Crew"} to do…`
                    : `Message ${bot?.name || "Crew"}…`
              }
              rows={1}
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  submit();
                }
              }}
            />
            <button
              type="button"
              className="aleph-ui-send"
              aria-label="Send message"
              disabled={!draft.trim() || busy}
              onClick={submit}
            >
              <MarkIcon name="send" />
            </button>
          </div>
          <div className="aleph-ui-composer-meta">
            <span>{bot ? [bot.provider, bot.model].filter(Boolean).join(" · ") || bot.kind || "Crew" : "Crew"}</span>
            <span>Cloud · Mode B</span>
          </div>
        </footer>
      </main>

      {showDetails && (
      <aside id="aleph-ui-details" className="aleph-ui-panel" aria-label="Thread details">
        <div className="aleph-ui-panel-section">
          <span className="aleph-ui-label">Context</span>
          <dl className="aleph-ui-facts">
            <div>
              <dt>Thread</dt>
              <dd>{thread ? thread.id.slice(0, 8) : "—"}</dd>
            </div>
            <div>
              <dt>Executor</dt>
              <dd>{thread?.executor || "cloud"}</dd>
            </div>
            <div>
              <dt>Crew</dt>
              <dd>{bot?.name || "—"}</dd>
            </div>
            <div>
              <dt>Pull request</dt>
              <dd>
                {thread?.repo_full_name
                  ? `${thread.repo_full_name}${thread.pr_number ? ` #${thread.pr_number}` : ""}`
                  : "—"}
              </dd>
            </div>
          </dl>
        </div>

        {latestSummary ? (
          <div className="aleph-ui-panel-section">
            <span className="aleph-ui-label">Latest summary</span>
            <div className="aleph-ui-summary-head">
              <strong>{latestSummary.title || "Task summary"}</strong>
              <span
                className="aleph-ui-summary-status"
                data-status={latestSummary.status || "completed"}
              >
                {statusLabel(latestSummary.status || "completed")}
              </span>
            </div>
            <dl className="aleph-ui-facts">
              <div>
                <dt>Changes</dt>
                <dd>
                  {latestSummary.files_changed
                    ? `${latestSummary.files_changed} file${
                        latestSummary.files_changed === 1 ? "" : "s"
                      }${
                        latestSummary.insertions || latestSummary.deletions
                          ? ` (+${latestSummary.insertions ?? 0} / -${latestSummary.deletions ?? 0})`
                          : ""
                      }`
                    : "No file changes"}
                </dd>
              </div>
              {latestSummary.verification ? (
                <div>
                  <dt>Verification</dt>
                  <dd>{latestSummary.verification.status || "recorded"}</dd>
                </div>
              ) : null}
              {latestSummary.checkpoint ? (
                <div>
                  <dt>Checkpoint</dt>
                  <dd className="aleph-ui-mono">
                    {String(latestSummary.checkpoint).slice(0, 12)}
                  </dd>
                </div>
              ) : null}
              {typeof latestSummary.turns === "number" ? (
                <div>
                  <dt>Turns</dt>
                  <dd>{latestSummary.turns}</dd>
                </div>
              ) : null}
            </dl>
          </div>
        ) : null}

        <div className="aleph-ui-panel-section">
          <span className="aleph-ui-label">Recent runs</span>
          {runs.length === 0 ? (
            <p className="aleph-ui-muted">No runs yet.</p>
          ) : (
            <ul className="aleph-ui-runs">
              {runs.slice(0, 6).map((run) => (
                <li key={run.id} data-status={run.status}>
                  <span className="aleph-ui-run-dot" aria-hidden="true" />
                  <div>
                    <strong>{statusLabel(run.status)}</strong>
                    <span>
                      {relTime(run.created_at)}
                      {run.turns_used ? ` · ${run.turns_used} turns` : ""}
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </div>

        <div className="aleph-ui-panel-section">
          <span className="aleph-ui-label">Sources</span>
          {latestSources.length === 0 ? (
            <p className="aleph-ui-muted">Pages cited in replies appear here.</p>
          ) : (
            <ol className="aleph-ui-source-list">
              {latestSources.map((source, index) => (
                <li key={source.url}>
                  <span>{index + 1}</span>
                  <a href={source.url} target="_blank" rel="noreferrer noopener">
                    {source.title || new URL(source.url).hostname.replace(/^www\./i, "")}
                  </a>
                </li>
              ))}
            </ol>
          )}
        </div>
      </aside>
      )}
    </div>
  );
}

function ApprovalCard({
  approval,
  onDecide,
}: {
  approval: ApprovalSummary;
  onDecide?: (id: string, decision: "approved" | "denied") => void | Promise<void>;
}) {
  const detail =
    typeof approval.payload?.summary === "string"
      ? approval.payload.summary
      : typeof approval.payload?.command === "string"
        ? approval.payload.command
        : JSON.stringify(approval.payload).slice(0, 220);
  return (
    <div className="aleph-ui-approval" role="alert">
      <div>
        <strong>Approval needed · {approval.kind.replace(/_/g, " ")}</strong>
        <span>{detail}</span>
      </div>
      {onDecide && (
        <div className="aleph-ui-approval-actions">
          <button type="button" className="aleph-ui-approve" onClick={() => void onDecide(approval.id, "approved")}>
            <MarkIcon name="check" />
            Approve
          </button>
          <button type="button" className="aleph-ui-deny" onClick={() => void onDecide(approval.id, "denied")}>
            <MarkIcon name="x" />
            Deny
          </button>
        </div>
      )}
    </div>
  );
}
