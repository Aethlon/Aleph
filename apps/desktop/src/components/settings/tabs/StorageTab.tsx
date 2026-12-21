import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Modal } from '../../ui/Modal';
import { Popover, PopoverAnchor, PopoverContent } from '../../ui/popover';
import { F, NumberSlider, Section, SettingRow, errorText as errText } from '../../../packages/settings/shared';
import { useHaruStore } from '../../../store/haruStore';
import {
  harnessListSessionsForCleanup,
  harnessThreadDelete,
  type HarnessSession,
} from '../../../lib/api/harness';
import {
  formatBytes,
  storageClean,
  storageReport,
  type StorageCleanResult,
  type StorageReport,
} from '../../../lib/api/storage';
import {
  STORAGE_RETENTION_MAX,
  STORAGE_RETENTION_MIN,
  useStorageSettings,
} from '../../../lib/storageSettings';

const DAY_MS = 24 * 60 * 60 * 1000;

/** Theme tokens, in the same order as the storage categories. */
const SEGMENT_COLORS = [
  'var(--avatar-1)',
  'var(--avatar-2)',
  'var(--avatar-3)',
  'var(--avatar-4)',
  'var(--avatar-5)',
  'var(--avatar-6)',
  'var(--avatar-7)',
  'var(--avatar-8)',
];

function percentage(bytes: number, total: number): number {
  return total > 0 ? (bytes / total) * 100 : 0;
}

function percentLabel(bytes: number, total: number): string {
  if (bytes <= 0) return '0%';
  const value = percentage(bytes, total);
  return value > 0 && value < 0.1 ? '<0.1%' : `${value.toFixed(1)}%`;
}

function measuredLabel(report: StorageReport): string {
  if (!report.measured_at_ms) return 'Not measured yet';
  const time = new Intl.DateTimeFormat(undefined, {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).format(new Date(report.measured_at_ms));
  return report.from_cache ? `Cached measurement from ${time}` : `Measured at ${time}`;
}

interface SessionThread {
  threadId: string;
  dir: string;
  title: string;
  startedAtMs: number;
  status: string;
  running: boolean;
}

function groupSessions(rows: HarnessSession[]): SessionThread[] {
  const byThread = new Map<string, HarnessSession[]>();
  for (const row of rows) {
    const key = row.thread_id || row.session_id;
    const list = byThread.get(key);
    if (list) list.push(row);
    else byThread.set(key, [row]);
  }
  const threads: SessionThread[] = [];
  for (const [threadId, group] of byThread) {
    group.sort((a, b) => a.started_at_ms - b.started_at_ms);
    const first = group[0];
    const latest = group[group.length - 1];
    threads.push({
      threadId,
      dir: latest.dir,
      title: (first.prompt || first.current_stage || threadId).trim(),
      startedAtMs: first.started_at_ms,
      status: latest.status,
      running: group.some(
        (session) => session.status === 'running' || session.status === 'queued',
      ),
    });
  }
  return threads.sort((a, b) => b.startedAtMs - a.startedAtMs);
}

function formatDate(ts: number): string {
  if (!Number.isFinite(ts) || ts <= 0) return 'Unknown time';
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return 'Unknown time';
  return new Intl.DateTimeFormat(undefined, {
    year: date.getFullYear() === new Date().getFullYear() ? undefined : 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date);
}

const cardStyle = {
  display: 'flex',
  flexDirection: 'column' as const,
  gap: 10,
  maxWidth: 760,
};

/** Action button without the shared component's always-on refresh glyph. */
function ActionButton({
  onClick,
  children,
  disabled,
  tone = 'default',
  title,
}: {
  onClick: () => void;
  children: ReactNode;
  disabled?: boolean;
  tone?: 'default' | 'danger';
  title?: string;
}) {
  const danger = tone === 'danger';
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        justifyContent: 'center',
        gap: 7,
        padding: '7px 13px',
        borderRadius: 'var(--radius-input)',
        border: danger
          ? '1px solid color-mix(in srgb, var(--error) 42%, transparent)'
          : '1px solid var(--border)',
        background: danger ? 'color-mix(in srgb, var(--error) 10%, transparent)' : 'var(--bg-card)',
        color: danger ? 'var(--error)' : 'var(--text-main)',
        fontSize: 'var(--font-xs)',
        fontFamily: F.sans,
        fontWeight: 500,
        cursor: disabled ? 'default' : 'pointer',
        opacity: disabled ? 0.55 : 1,
        transition: 'background 0.14s ease, border-color 0.14s ease, opacity 0.14s ease',
      }}
    >
      {children}
    </button>
  );
}

export default function StorageTab() {
  const projects = useHaruStore((s) => s.projects);
  const retentionDays = useStorageSettings((s) => s.retentionDays);
  const setRetentionDays = useStorageSettings((s) => s.setRetentionDays);

  const projectDirs = useMemo(
    () => Array.from(new Set(projects.map((project) => project.path).filter(Boolean))),
    [projects],
  );

  const [report, setReport] = useState<StorageReport | null>(null);
  const [loading, setLoading] = useState(true);
  const [notice, setNotice] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null);
  const [lastClean, setLastClean] = useState<StorageCleanResult | null>(null);
  const [confirmClean, setConfirmClean] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const alive = useRef(true);

  const [reviewOpen, setReviewOpen] = useState(false);
  const [reviewThreads, setReviewThreads] = useState<SessionThread[]>([]);
  const [keep, setKeep] = useState<Set<string>>(() => new Set());
  const [loadingReview, setLoadingReview] = useState(false);
  const [reviewError, setReviewError] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const refreshReport = useCallback(async (force = false) => {
    setLoading(true);
    try {
      const next = await storageReport(projectDirs, force);
      if (alive.current) setReport(next);
    } catch (error) {
      if (alive.current) {
        setNotice({ tone: 'error', text: `Could not read storage usage: ${errText(error)}` });
      }
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [projectDirs]);

  useEffect(() => {
    alive.current = true;
    void refreshReport(false);
    return () => {
      alive.current = false;
    };
  }, [refreshReport]);

  const entries = report?.entries ?? [];
  const totalBytes = report?.total_bytes ?? 0;
  const [activeEntryId, setActiveEntryId] = useState<string | null>(null);
  const activeEntry = entries.find((entry) => entry.id === activeEntryId) ?? null;
  const hoverTimer = useRef<number | null>(null);

  const showEntry = (id: string) => {
    if (hoverTimer.current !== null) {
      window.clearTimeout(hoverTimer.current);
      hoverTimer.current = null;
    }
    setActiveEntryId(id);
  };

  const hideEntrySoon = () => {
    if (hoverTimer.current !== null) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => {
      hoverTimer.current = null;
      setActiveEntryId(null);
    }, 120);
  };

  useEffect(() => () => {
    if (hoverTimer.current !== null) window.clearTimeout(hoverTimer.current);
  }, []);

  const cutoff = Date.now() - retentionDays * DAY_MS;

  const runClean = async () => {
    setCleaning(true);
    setNotice(null);
    try {
      const result = await storageClean(projectDirs, retentionDays);
      setLastClean(result);
      setConfirmClean(false);
      setNotice({
        tone: 'ok',
        text:
          result.freed_bytes > 0
            ? `Freed ${formatBytes(result.freed_bytes)} · ${result.removed_logs} log file(s) removed · ${result.vacuumed_databases} database(s) compacted.`
            : `Nothing to free. ${result.removed_logs} old log file(s) removed; ${result.vacuumed_databases} database(s) compacted.`,
      });
      await refreshReport(true);
    } catch (error) {
      setConfirmClean(false);
      setNotice({ tone: 'error', text: `Cleanup failed: ${errText(error)}` });
    } finally {
      setCleaning(false);
    }
  };

  const openReview = async () => {
    setLoadingReview(true);
    setReviewError(null);
    setConfirmed(false);
    setNotice(null);
    try {
      const sessions = await harnessListSessionsForCleanup();
      const candidates = groupSessions(sessions).filter(
        (thread) => thread.startedAtMs > 0 && thread.startedAtMs < cutoff && !thread.running,
      );
      setReviewThreads(candidates);
      // Keeping is the default. The user has to opt a thread into deletion.
      setKeep(new Set(candidates.map((thread) => thread.threadId)));
      setReviewOpen(true);
    } catch (error) {
      setNotice({ tone: 'error', text: `Could not load sessions: ${errText(error)}` });
    } finally {
      setLoadingReview(false);
    }
  };

  const toggleKeep = (threadId: string) => {
    setKeep((current) => {
      const next = new Set(current);
      if (next.has(threadId)) next.delete(threadId);
      else next.add(threadId);
      return next;
    });
  };

  const toDelete = reviewThreads.filter((thread) => !keep.has(thread.threadId));

  const deleteSelected = async () => {
    if (deleting || toDelete.length === 0 || !confirmed) return;
    setDeleting(true);
    setReviewError(null);
    const failures: string[] = [];
    for (const thread of toDelete) {
      try {
        await harnessThreadDelete(thread.threadId, thread.dir);
      } catch (error) {
        failures.push(`${thread.title || thread.threadId}: ${errText(error)}`);
      }
    }
    setDeleting(false);
    setConfirmed(false);
    if (failures.length > 0) {
      setReviewError(
        failures.length === toDelete.length
          ? `No sessions were deleted. ${failures[0]}`
          : `Deleted ${toDelete.length - failures.length} session(s). ${failures.length} failed: ${failures[0]}`,
      );
      // Keep the modal open so the failure is visible and a retry is one click.
      await refreshReport(true);
      return;
    }
    setReviewOpen(false);
    setNotice({
      tone: 'ok',
      text: `Deleted ${toDelete.length} session${toDelete.length === 1 ? '' : 's'}. Worktrees were preserved.`,
    });
    await refreshReport(true);
  };

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      <Section title="Disk usage">
        <div style={cardStyle}>
          <div
            style={{
              display: 'flex',
              alignItems: 'flex-end',
              justifyContent: 'space-between',
              gap: 16,
              padding: '16px 18px',
              borderRadius: 'var(--radius-card)',
              background: 'var(--bg-base)',
              boxShadow: 'var(--dock-ring)',
            }}
          >
            <div>
              <div style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', letterSpacing: '0.08em' }}>
                TOTAL ON DISK
              </div>
              <div style={{ fontFamily: F.sans, fontSize: 'var(--font-5xl)', fontWeight: 550, letterSpacing: '-0.03em' }}>
                {loading && !report ? '…' : formatBytes(totalBytes)}
              </div>
              {report && (
                <div style={{ marginTop: 2, fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
                  {measuredLabel(report)}
                </div>
              )}
            </div>
            <ActionButton onClick={() => void refreshReport(true)} disabled={loading} title="Re-measure every storage category">
              {loading ? 'Measuring…' : 'Refresh'}
            </ActionButton>
          </div>

          {loading && !report ? (
            <div
              role="status"
              aria-label="Measuring storage usage"
              style={{ height: 18, borderRadius: '6px', background: 'var(--overlay-active)', opacity: 0.7 }}
            />
          ) : entries.length === 0 ? (
            <div style={{ padding: '14px 12px', borderRadius: 'var(--radius-input)', background: 'var(--bg-base)', fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-dim)' }}>
              No storage categories were reported.
            </div>
          ) : (
            <>
              <Popover
                open={activeEntry !== null}
                onOpenChange={(open) => {
                  if (!open) setActiveEntryId(null);
                }}
              >
                <PopoverAnchor asChild>
                  <div
                    className="haru-storage-bar"
                    role="img"
                    aria-label={`Storage usage total ${formatBytes(totalBytes)}. ${entries
                      .map((entry) => `${entry.label} ${formatBytes(entry.bytes)} ${percentLabel(entry.bytes, totalBytes)}`)
                      .join('; ')}`}
                    onMouseLeave={hideEntrySoon}
                    style={{
                      display: 'flex',
                      height: 18,
                      overflow: 'hidden',
                      borderRadius: '6px',
                      background: 'var(--overlay-active)',
                      boxShadow: 'var(--dock-ring)',
                    }}
                  >
                    {entries.map((entry, index) => (
                      <span
                        key={entry.id}
                        aria-hidden="true"
                        onMouseEnter={() => showEntry(entry.id)}
                        style={{
                          flexGrow: entry.bytes,
                          flexBasis: 0,
                          minWidth: 0,
                          background: SEGMENT_COLORS[index % SEGMENT_COLORS.length],
                          opacity: activeEntryId && activeEntryId !== entry.id ? 0.45 : 1,
                          transition: 'opacity 0.12s ease',
                        }}
                      />
                    ))}
                  </div>
                </PopoverAnchor>
                <PopoverContent
                  align="start"
                  side="bottom"
                  sideOffset={8}
                  onOpenAutoFocus={(event) => event.preventDefault()}
                  onMouseEnter={() => {
                    if (hoverTimer.current !== null) {
                      window.clearTimeout(hoverTimer.current);
                      hoverTimer.current = null;
                    }
                  }}
                  onMouseLeave={hideEntrySoon}
                  style={{
                    width: 340,
                    maxWidth: 'min(340px, calc(100vw - 32px))',
                    padding: 12,
                    borderRadius: 10,
                    border: '1px solid var(--border-strong, var(--border))',
                    background: 'var(--bg-panel)',
                    boxShadow: 'var(--elevation-modal), var(--dock-ring)',
                    color: 'var(--text-main)',
                    fontFamily: F.sans,
                  }}
                >
                  {activeEntry && (
                    <div>
                      <div style={{ display: 'flex', alignItems: 'baseline', justifyContent: 'space-between', gap: 10 }}>
                        <strong style={{ fontSize: 'var(--font-xs)', fontWeight: 600 }}>{activeEntry.label}</strong>
                        <span style={{ fontFamily: F.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', textAlign: 'right' }}>
                          {formatBytes(activeEntry.bytes)} · {percentLabel(activeEntry.bytes, totalBytes)}
                          <br />
                          {activeEntry.bytes.toLocaleString()} bytes
                        </span>
                      </div>
                      <div style={{ marginTop: 6, fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', lineHeight: 1.5 }}>
                        {activeEntry.detail}
                      </div>
                      <div
                        style={{
                          marginTop: 7,
                          fontFamily: 'var(--font-mono)',
                          fontSize: 'var(--font-3xs)',
                          color: 'var(--text-faint)',
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                        title={activeEntry.path}
                      >
                        {activeEntry.path}
                      </div>
                    </div>
                  )}
                </PopoverContent>
              </Popover>

              <ul
                aria-label="Storage categories"
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 1,
                  margin: 0,
                  padding: 0,
                  listStyle: 'none',
                }}
              >
                {entries.map((entry, index) => (
                  <li key={entry.id}>
                    <button
                      type="button"
                      onMouseEnter={() => showEntry(entry.id)}
                      onMouseLeave={hideEntrySoon}
                      onFocus={() => showEntry(entry.id)}
                      onBlur={() => setActiveEntryId(null)}
                      onClick={() => showEntry(entry.id)}
                      aria-label={`${entry.label}: ${formatBytes(entry.bytes)}, ${entry.bytes.toLocaleString()} bytes, ${percentLabel(entry.bytes, totalBytes)}. ${entry.detail}`}
                      style={{
                        display: 'grid',
                        gridTemplateColumns: '10px minmax(0, 1fr) auto auto',
                        alignItems: 'center',
                        gap: 10,
                        width: '100%',
                        padding: '7px 4px',
                        border: 0,
                        borderRadius: '6px',
                        background: activeEntryId === entry.id ? 'var(--overlay-hover)' : 'transparent',
                        color: 'var(--text-main)',
                        fontFamily: F.sans,
                        textAlign: 'left',
                        cursor: 'default',
                        outline: 'none',
                      }}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter' || event.key === ' ') {
                          event.preventDefault();
                          showEntry(entry.id);
                        }
                      }}
                      onFocusCapture={(event) => {
                        event.currentTarget.style.outline = '1px solid var(--accent)';
                        event.currentTarget.style.outlineOffset = '-1px';
                      }}
                      onBlurCapture={(event) => {
                        event.currentTarget.style.outline = 'none';
                      }}
                    >
                      <span
                        aria-hidden="true"
                        style={{
                          width: 10,
                          height: 10,
                          borderRadius: 3,
                          background: SEGMENT_COLORS[index % SEGMENT_COLORS.length],
                        }}
                      />
                      <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontSize: 'var(--font-xs)' }}>
                        {entry.label}
                      </span>
                      <span style={{ fontFamily: F.mono, fontSize: 'var(--font-2xs)', color: 'var(--text-muted)' }}>
                        {formatBytes(entry.bytes)}
                      </span>
                      <span style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', minWidth: 44, textAlign: 'right' }}>
                        {percentLabel(entry.bytes, totalBytes)}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            </>
          )}
        </div>
      </Section>

      <Section title="Logs and retention">
        <div style={cardStyle}>
          <SettingRow
            label="Keep logs for"
            hint="Rotated Aleph logs older than this are deleted by Clean up. The value is saved for the next launch."
          >
            <NumberSlider
              value={retentionDays}
              min={STORAGE_RETENTION_MIN}
              max={STORAGE_RETENTION_MAX}
              step={1}
              suffix="days"
              ariaLabel="Log and session retention in days"
              onChange={setRetentionDays}
            />
          </SettingRow>
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
            <ActionButton onClick={() => setConfirmClean(true)} disabled={cleaning || loading} tone="danger">
              {cleaning ? 'Cleaning…' : 'Clean up now'}
            </ActionButton>
            <span style={{ fontFamily: F.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
              Removes rotated logs older than {retentionDays} day{retentionDays === 1 ? '' : 's'} and compacts the local databases.
              Transcripts are not deleted here.
            </span>
          </div>
          {lastClean && (
            <div style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-muted)' }}>
              last run: {formatBytes(lastClean.freed_bytes)} freed · {lastClean.removed_logs} log(s) · {lastClean.vacuumed_databases} db(s)
            </div>
          )}
          {report?.log_path && (
            <div style={{ fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', wordBreak: 'break-all' }}>
              logs: {report.log_path}
            </div>
          )}
        </div>
      </Section>

      <Section title="Session history">
        <div style={cardStyle}>
          <SettingRow
            label="Old transcripts"
            hint={`Review sessions older than ${retentionDays} day${retentionDays === 1 ? '' : 's'} before removing them. This deletes runs, transcripts, checkpoints and attachments; isolated worktrees are preserved.`}
          >
            <ActionButton onClick={() => void openReview()} disabled={loadingReview}>
              {loadingReview ? 'Loading…' : 'Review old sessions'}
            </ActionButton>
          </SettingRow>
        </div>
      </Section>

      {notice && (
        <div
          role="status"
          style={{
            maxWidth: 760,
            padding: '10px 12px',
            borderRadius: 9,
            fontFamily: F.sans,
            fontSize: 'var(--font-xs)',
            lineHeight: 1.5,
            color: notice.tone === 'error' ? 'var(--error)' : 'var(--text-muted)',
            background: notice.tone === 'error'
              ? 'color-mix(in srgb, var(--error) 10%, transparent)'
              : 'var(--bg-base)',
            boxShadow: notice.tone === 'error' ? 'none' : 'var(--dock-ring)',
          }}
        >
          {notice.text}
        </div>
      )}

      <Modal
        open={confirmClean}
        onClose={() => {
          if (!cleaning) setConfirmClean(false);
        }}
        title="Clean up storage?"
        size="sm"
      >
        <p style={{ margin: '0 0 16px', fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.6 }}>
          Rotated logs older than {retentionDays} day{retentionDays === 1 ? '' : 's'} will be
          deleted and the local databases will be compacted. Session transcripts stay until you
          delete them from the review below.
        </p>
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <ActionButton onClick={() => setConfirmClean(false)} disabled={cleaning}>Cancel</ActionButton>
          <ActionButton onClick={() => void runClean()} disabled={cleaning} tone="danger">
            {cleaning ? 'Cleaning…' : 'Delete old logs'}
          </ActionButton>
        </div>
      </Modal>

      <Modal
        open={reviewOpen}
        onClose={() => {
          if (!deleting) setReviewOpen(false);
        }}
        title="Review old sessions"
        size="lg"
        ariaLabel="Review old sessions before deleting"
      >
        <p style={{ margin: '0 0 12px', fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.6 }}>
          {reviewThreads.length === 0
            ? `No finished sessions are older than ${retentionDays} day${retentionDays === 1 ? '' : 's'}.`
            : `Sessions older than ${retentionDays} day${retentionDays === 1 ? '' : 's'}. Everything is kept by default; untick a session to delete it.`}
        </p>

        {reviewThreads.length > 0 && (
          <>
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10, marginBottom: 8 }}>
              <span style={{ fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>
                {keep.size} kept · {toDelete.length} to delete
              </span>
              <ActionButton onClick={() => setKeep(new Set(reviewThreads.map((thread) => thread.threadId)))}>
                Keep all
              </ActionButton>
            </div>
            <div
              style={{
                maxHeight: 320,
                overflowY: 'auto',
                display: 'flex',
                flexDirection: 'column',
                gap: 4,
                border: '1px solid var(--border-subtle)',
                borderRadius: 9,
                padding: 6,
                background: 'var(--bg-base)',
              }}
            >
              {reviewThreads.map((thread) => {
                const kept = keep.has(thread.threadId);
                return (
                  <label
                    key={thread.threadId}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      gap: 10,
                      padding: '8px 10px',
                      borderRadius: 7,
                      cursor: 'pointer',
                      background: kept ? 'transparent' : 'color-mix(in srgb, var(--error) 7%, transparent)',
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={kept}
                      onChange={() => toggleKeep(thread.threadId)}
                      aria-label={`Keep ${thread.title || 'untitled session'}`}
                      style={{ accentColor: 'var(--accent)', width: 14, height: 14, flexShrink: 0 }}
                    />
                    <span style={{ flex: 1, minWidth: 0 }}>
                      <span style={{ display: 'block', fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {thread.title || 'Untitled session'}
                      </span>
                      <span style={{ display: 'block', fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {formatDate(thread.startedAtMs)} · {thread.dir.split(/[/\\]/).filter(Boolean).pop() || thread.dir}
                      </span>
                    </span>
                    <span style={{ flexShrink: 0, fontFamily: F.sans, fontSize: 'var(--font-3xs)', color: kept ? 'var(--text-dim)' : 'var(--error)' }}>
                      {kept ? 'kept' : 'delete'}
                    </span>
                  </label>
                );
              })}
            </div>

            <label style={{ display: 'flex', alignItems: 'flex-start', gap: 8, marginTop: 14, fontFamily: F.sans, fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.5, cursor: 'pointer' }}>
              <input
                type="checkbox"
                checked={confirmed}
                onChange={(event) => setConfirmed(event.target.checked)}
                style={{ accentColor: 'var(--error)', width: 14, height: 14, marginTop: 2, flexShrink: 0 }}
              />
              <span>
                I understand the unticked sessions are removed from this device. Their isolated
                worktrees stay on disk, but the transcript and checkpoints cannot be recovered.
              </span>
            </label>
          </>
        )}

        {reviewError && (
          <div role="alert" style={{ marginTop: 12, padding: '9px 11px', borderRadius: 'var(--radius-input)', background: 'color-mix(in srgb, var(--error) 10%, transparent)', color: 'var(--error)', fontFamily: F.sans, fontSize: 'var(--font-2xs)', lineHeight: 1.5 }}>
            {reviewError}
          </div>
        )}

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 18 }}>
          <ActionButton onClick={() => setReviewOpen(false)} disabled={deleting}>Cancel</ActionButton>
          <ActionButton
            onClick={() => void deleteSelected()}
            disabled={deleting || toDelete.length === 0 || !confirmed}
            tone="danger"
          >
            {deleting
              ? 'Deleting…'
              : `Delete ${toDelete.length} session${toDelete.length === 1 ? '' : 's'}`}
          </ActionButton>
        </div>
      </Modal>
    </div>
  );
}
