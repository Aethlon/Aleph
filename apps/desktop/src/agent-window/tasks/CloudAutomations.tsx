import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowClockwiseIcon,
  ArrowRightIcon,
  CircleNotchIcon,
  PauseIcon,
  PencilSimpleIcon,
  PlayIcon,
  PlusIcon,
  RobotIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { toast } from 'sonner';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '../../components/ui/table';
import { Modal } from '../../packages/ui/primitives/Modal';
import { createCloudTransport } from '../../lib/transport/cloud';
import './cloudAutomations.css';

const { invoke } = createCloudTransport();

export type AutomationInput = {
  name: string;
  prompt: string;
  bot_id: string;
  interval_minutes: number | null;
  enabled: boolean;
};

export type Automation = AutomationInput & {
  id: string;
  next_run_at: string | null;
  last_run_at: string | null;
  latest_run: { id: string; status: string; thread_id: string } | null;
};

export type AutomationClient = {
  list(): Promise<Automation[]>;
  crew(): Promise<{ id: string; name: string }[]>;
  create(input: AutomationInput): Promise<void>;
  update(id: string, input: Partial<AutomationInput>): Promise<void>;
  run(id: string, requestId: string): Promise<void>;
  delete(id: string): Promise<void>;
};

type AutomationListResponse =
  | { automations?: Automation[] }
  | Automation[]
  | null
  | undefined;

type BotRow = {
  id?: unknown;
  name?: unknown;
};

/**
 * Stable native client for Aleph Cloud automations. Every call goes through the
 * fixed-origin, allowlisted cloud bridge; the webview never holds an access
 * token or talks to a browser-supplied origin.
 */
export const cloudAutomationClient: AutomationClient = {
  async list() {
    const response = await invoke<AutomationListResponse>('automation_list');
    if (Array.isArray(response)) return response;
    if (response && typeof response === 'object' && Array.isArray(response.automations)) {
      return response.automations;
    }
    throw new Error('Could not load automations.');
  },

  async crew() {
    const bots = await invoke<BotRow[] | null | undefined>('bot_list');
    if (!Array.isArray(bots)) return [];
    return bots
      .filter(
        (bot): bot is { id: string; name?: unknown } =>
          Boolean(bot) && typeof bot.id === 'string' && bot.id.length > 0,
      )
      .map((bot) => ({
        id: bot.id,
        name: typeof bot.name === 'string' && bot.name.trim() ? bot.name : bot.id,
      }));
  },

  async create(input) {
    await invoke<void>('automation_create', { input });
  },

  async update(id, input) {
    await invoke<void>('automation_update', { automationId: id, input });
  },

  async run(id, requestId) {
    await invoke<void>('automation_run', { automationId: id, requestId });
  },

  async delete(id) {
    await invoke<void>('automation_delete', { automationId: id });
  },
};

const INTERVAL_OPTIONS: Array<{ value: string; label: string }> = [
  { value: '', label: 'Manual only' },
  { value: '15', label: 'Every 15 minutes' },
  { value: '60', label: 'Every hour' },
  { value: '1440', label: 'Daily' },
  { value: '10080', label: 'Weekly' },
];

function scheduleLabel(minutes: number | null): string {
  if (minutes === null) return 'Manual only';
  if (minutes === 15) return 'Every 15 minutes';
  if (minutes === 60) return 'Every hour';
  if (minutes === 1440) return 'Daily';
  if (minutes === 10080) return 'Weekly';
  if (minutes % 60 === 0) return `Every ${minutes / 60} hours`;
  return `Every ${minutes} minutes`;
}

function formatWhen(value: string | null | undefined): string {
  if (!value) return '—';
  const ts = Date.parse(value);
  if (!Number.isFinite(ts)) return value;
  return new Date(ts).toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  });
}

function runTone(status: string | null | undefined): string {
  const value = (status ?? '').trim().toLowerCase();
  if (value === 'completed' || value === 'complete' || value === 'succeeded') return 'success';
  if (value === 'failed' || value === 'error') return 'error';
  if (value === 'queued' || value === 'running' || value === 'pending' || value === 'waiting_approval') {
    return 'active';
  }
  return 'muted';
}

function statusLabel(status: string | null | undefined): string {
  const value = (status ?? '').trim().replace(/[_-]+/g, ' ');
  if (!value) return 'Idle';
  return value.charAt(0).toUpperCase() + value.slice(1);
}

function errorText(cause: unknown, fallback: string): string {
  if (cause instanceof Error && cause.message.trim()) return cause.message.trim();
  if (typeof cause === 'string' && cause.trim()) return cause.trim();
  return fallback;
}

function newRequestId(): string {
  const source = typeof globalThis !== 'undefined' ? globalThis.crypto : undefined;
  if (source && typeof source.randomUUID === 'function') return source.randomUUID();
  return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (char) => {
    const random = (Math.random() * 16) | 0;
    const value = char === 'x' ? random : (random & 0x3) | 0x8;
    return value.toString(16);
  });
}

export interface CloudAutomationsProps {
  onOpenThread: (id: string) => void;
}

export function CloudAutomations({ onOpenThread }: CloudAutomationsProps) {
  const [automations, setAutomations] = useState<Automation[]>([]);
  const [crew, setCrew] = useState<{ id: string; name: string }[]>([]);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [deleteId, setDeleteId] = useState<string | null>(null);

  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<Automation | null>(null);
  const [draftName, setDraftName] = useState('');
  const [draftPrompt, setDraftPrompt] = useState('');
  const [draftBotId, setDraftBotId] = useState('');
  const [draftInterval, setDraftInterval] = useState('60');
  const [draftEnabled, setDraftEnabled] = useState(true);
  const [saving, setSaving] = useState(false);

  const load = useCallback(async (manual = false) => {
    if (manual) setRefreshing(true);
    try {
      const [listResult, crewResult] = await Promise.allSettled([
        cloudAutomationClient.list(),
        cloudAutomationClient.crew(),
      ]);
      if (listResult.status === 'fulfilled') {
        setAutomations(Array.isArray(listResult.value) ? listResult.value : []);
        setError(null);
      } else {
        setError(errorText(listResult.reason, 'Could not load automations.'));
      }
      if (crewResult.status === 'fulfilled') {
        setCrew(Array.isArray(crewResult.value) ? crewResult.value : []);
      }
    } finally {
      setLoading(false);
      setRefreshing(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const crewName = useMemo(() => {
    const map = new Map(crew.map((member) => [member.id, member.name]));
    return (id: string) => map.get(id) ?? id;
  }, [crew]);

  const openCreate = () => {
    setEditing(null);
    setDraftName('');
    setDraftPrompt('');
    setDraftBotId(crew[0]?.id ?? '');
    setDraftInterval('60');
    setDraftEnabled(true);
    setModalOpen(true);
  };

  const openEdit = (automation: Automation) => {
    setEditing(automation);
    setDraftName(automation.name);
    setDraftPrompt(automation.prompt);
    setDraftBotId(automation.bot_id);
    const intervalValue = automation.interval_minutes === null ? '' : String(automation.interval_minutes);
    setDraftInterval(
      INTERVAL_OPTIONS.some((option) => option.value === intervalValue) ? intervalValue : '60',
    );
    setDraftEnabled(automation.enabled);
    setModalOpen(true);
  };

  const save = async () => {
    const name = draftName.trim();
    const prompt = draftPrompt.trim();
    if (!name || !prompt || !draftBotId) {
      toast.error('Name, prompt and Crew member are required.');
      return;
    }
    if (saving) return;
    setSaving(true);
    const input: AutomationInput = {
      name,
      prompt,
      bot_id: draftBotId,
      interval_minutes: draftInterval === '' ? null : Number(draftInterval),
      enabled: draftEnabled,
    };
    try {
      if (editing) {
        await cloudAutomationClient.update(editing.id, input);
        toast.success('Automation updated', { description: name });
      } else {
        await cloudAutomationClient.create(input);
        toast.success('Automation created', { description: name });
      }
      setModalOpen(false);
      await load();
    } catch (cause) {
      toast.error('Could not save the automation', {
        description: errorText(cause, 'Request failed.'),
      });
    } finally {
      setSaving(false);
    }
  };

  const runNow = async (automation: Automation) => {
    if (busyId) return;
    setBusyId(automation.id);
    try {
      await cloudAutomationClient.run(automation.id, newRequestId());
      toast.success('Automation started', { description: automation.name });
      await load();
    } catch (cause) {
      toast.error('Could not run the automation', {
        description: errorText(cause, 'Request failed.'),
      });
    } finally {
      setBusyId(null);
    }
  };

  const toggleEnabled = async (automation: Automation) => {
    if (busyId) return;
    setBusyId(automation.id);
    try {
      await cloudAutomationClient.update(automation.id, { enabled: !automation.enabled });
      await load();
    } catch (cause) {
      toast.error('Could not update the automation', {
        description: errorText(cause, 'Request failed.'),
      });
    } finally {
      setBusyId(null);
    }
  };

  const remove = async (automation: Automation) => {
    if (busyId) return;
    setBusyId(automation.id);
    try {
      await cloudAutomationClient.delete(automation.id);
      setDeleteId(null);
      toast.success('Automation deleted', { description: automation.name });
      await load();
    } catch (cause) {
      toast.error('Could not delete the automation', {
        description: errorText(cause, 'Request failed.'),
      });
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="haru-automations-page">
      <header className="haru-automations-head">
        <div>
          <h1>Automations</h1>
          <p>Scheduled cloud tasks run by your Crew. Pick one to see its runs.</p>
        </div>
        <div className="haru-automations-actions">
          <button
            type="button"
            className="haru-automations-icon-btn"
            aria-label="Refresh automations"
            title="Refresh"
            disabled={refreshing}
            onClick={() => void load(true)}
          >
            <PhosphorIcon
              icon={ArrowClockwiseIcon}
              size={15}
              strokeWidth={1.8}
              color="currentColor"
              className={refreshing ? 'haru-automations-spin' : undefined}
            />
          </button>
          <button type="button" className="haru-automations-primary" onClick={openCreate}>
            <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={2} color="currentColor" />
            New automation
          </button>
        </div>
      </header>

      {error ? (
        <div className="haru-automations-error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
          <span>{error}</span>
          <button type="button" onClick={() => void load(true)}>
            Retry
          </button>
        </div>
      ) : null}

      <section className="haru-automations-card" aria-label="Automations">
        {loading ? (
          <div className="haru-automations-skeletons" role="status" aria-label="Loading automations">
            <span />
            <span />
            <span />
          </div>
        ) : automations.length === 0 ? (
          <div className="haru-automations-empty">
            <strong>No automations yet</strong>
            <span>Create one to run a Crew task on a schedule in Aleph Cloud.</span>
            <button type="button" className="haru-automations-primary" onClick={openCreate}>
              <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={2} color="currentColor" />
              New automation
            </button>
          </div>
        ) : (
          <Table className="haru-automations-table">
            <TableHeader>
              <TableRow>
                <TableHead>Automation</TableHead>
                <TableHead>Crew</TableHead>
                <TableHead>Schedule</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>Last run</TableHead>
                <TableHead>Next run</TableHead>
                <TableHead aria-label="Actions" />
              </TableRow>
            </TableHeader>
            <TableBody>
              {automations.map((automation) => {
                const busy = busyId === automation.id;
                const latest = automation.latest_run;
                const latestTone = latest ? runTone(latest.status) : 'muted';
                return (
                  <TableRow key={automation.id}>
                    <TableCell>
                      <span className="haru-automations-name">{automation.name}</span>
                      <span className="haru-automations-prompt">{automation.prompt}</span>
                    </TableCell>
                    <TableCell>
                      <span className="haru-automations-agent">
                        <PhosphorIcon icon={RobotIcon} size={13} strokeWidth={1.7} color="currentColor" />
                        {crewName(automation.bot_id)}
                      </span>
                    </TableCell>
                    <TableCell>{scheduleLabel(automation.interval_minutes)}</TableCell>
                    <TableCell>
                      <span className="haru-automations-badge" data-tone={automation.enabled ? 'success' : 'muted'}>
                        {automation.enabled ? 'Enabled' : 'Paused'}
                      </span>
                    </TableCell>
                    <TableCell>
                      {latest ? (
                        <span className="haru-automations-last">
                          <span className="haru-automations-badge" data-tone={latestTone}>
                            {runTone(latest.status) === 'active' ? (
                              <PhosphorIcon
                                icon={CircleNotchIcon}
                                size={11}
                                strokeWidth={2}
                                color="currentColor"
                                className="haru-automations-spin"
                              />
                            ) : null}
                            {statusLabel(latest.status)}
                          </span>
                          <span className="haru-automations-when">{formatWhen(automation.last_run_at)}</span>
                          {latest.thread_id ? (
                            <button
                              type="button"
                              className="haru-automations-link"
                              onClick={() => onOpenThread(latest.thread_id)}
                            >
                              Open
                              <PhosphorIcon icon={ArrowRightIcon} size={10} strokeWidth={2} color="currentColor" />
                            </button>
                          ) : null}
                        </span>
                      ) : (
                        <span className="haru-automations-when">Never</span>
                      )}
                    </TableCell>
                    <TableCell>
                      <span className="haru-automations-when">
                        {automation.enabled ? formatWhen(automation.next_run_at) : '—'}
                      </span>
                    </TableCell>
                    <TableCell>
                      {deleteId === automation.id ? (
                        <span className="haru-automations-confirm">
                          <button
                            type="button"
                            className="haru-automations-danger"
                            disabled={busy}
                            onClick={() => void remove(automation)}
                          >
                            Delete
                          </button>
                          <button type="button" disabled={busy} onClick={() => setDeleteId(null)}>
                            Cancel
                          </button>
                        </span>
                      ) : (
                        <span className="haru-automations-row-actions">
                          <button
                            type="button"
                            aria-label={`Run ${automation.name} now`}
                            title="Run now"
                            disabled={busy}
                            onClick={() => void runNow(automation)}
                          >
                            <PhosphorIcon
                              icon={busy ? CircleNotchIcon : PlayIcon}
                              size={13}
                              strokeWidth={1.9}
                              color="currentColor"
                              className={busy ? 'haru-automations-spin' : undefined}
                            />
                          </button>
                          <button
                            type="button"
                            aria-label={automation.enabled ? `Pause ${automation.name}` : `Enable ${automation.name}`}
                            title={automation.enabled ? 'Pause' : 'Enable'}
                            disabled={busy}
                            onClick={() => void toggleEnabled(automation)}
                          >
                            <PhosphorIcon
                              icon={automation.enabled ? PauseIcon : PlayIcon}
                              size={13}
                              strokeWidth={1.9}
                              color="currentColor"
                            />
                          </button>
                          <button
                            type="button"
                            aria-label={`Edit ${automation.name}`}
                            title="Edit"
                            disabled={busy}
                            onClick={() => openEdit(automation)}
                          >
                            <PhosphorIcon icon={PencilSimpleIcon} size={13} strokeWidth={1.8} color="currentColor" />
                          </button>
                          <button
                            type="button"
                            aria-label={`Delete ${automation.name}`}
                            title="Delete"
                            disabled={busy}
                            onClick={() => setDeleteId(automation.id)}
                          >
                            <PhosphorIcon icon={TrashIcon} size={13} strokeWidth={1.8} color="currentColor" />
                          </button>
                        </span>
                      )}
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        )}
      </section>

      <Modal
        open={modalOpen}
        onClose={() => {
          if (!saving) setModalOpen(false);
        }}
        title={editing ? 'Edit automation' : 'New automation'}
        ariaLabel={editing ? 'Edit automation' : 'New automation'}
        size="md"
      >
        <form
          className="haru-automations-form"
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <label>
            <span>Name</span>
            <input
              type="text"
              placeholder="Daily triage"
              value={draftName}
              disabled={saving}
              onChange={(event) => setDraftName(event.target.value)}
            />
          </label>
          <label>
            <span>Prompt</span>
            <textarea
              rows={4}
              placeholder="What should the Crew member do each run?"
              value={draftPrompt}
              disabled={saving}
              onChange={(event) => setDraftPrompt(event.target.value)}
            />
          </label>
          <div className="haru-automations-form-row">
            <label>
              <span>Crew member</span>
              <select
                value={draftBotId}
                disabled={saving || crew.length === 0}
                onChange={(event) => setDraftBotId(event.target.value)}
              >
                {crew.length === 0 ? <option value="">Default Crew</option> : null}
                {crew.map((member) => (
                  <option key={member.id} value={member.id}>
                    {member.name}
                  </option>
                ))}
              </select>
            </label>
            <label>
              <span>Schedule</span>
              <select
                value={draftInterval}
                disabled={saving}
                onChange={(event) => setDraftInterval(event.target.value)}
              >
                {INTERVAL_OPTIONS.map((option) => (
                  <option key={option.value || 'manual'} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <label className="haru-automations-check">
            <input
              type="checkbox"
              checked={draftEnabled}
              disabled={saving}
              onChange={(event) => setDraftEnabled(event.target.checked)}
            />
            <span>Enabled</span>
          </label>
          <div className="haru-automations-form-actions">
            <button
              type="button"
              className="haru-automations-btn"
              disabled={saving}
              onClick={() => setModalOpen(false)}
            >
              Cancel
            </button>
            <button type="submit" className="haru-automations-primary" disabled={saving}>
              {saving ? 'Saving…' : editing ? 'Save changes' : 'Create automation'}
            </button>
          </div>
        </form>
      </Modal>
    </div>
  );
}

export default CloudAutomations;
