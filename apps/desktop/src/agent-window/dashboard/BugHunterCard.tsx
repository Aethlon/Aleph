import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ArrowClockwiseIcon,
  BugIcon,
  PlayIcon,
  TrashIcon,
  WarningCircleIcon,
  WrenchIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  bugHunterClear,
  bugHunterDismiss,
  bugHunterList,
  bugHunterScan,
  bugHunterSetup,
  bugHunterState,
  type BugHunterFinding,
  type BugHunterState,
} from '../../lib/api/bugHunter';
import { invoke } from '../../lib/transport';
import { useAgentWindowStore } from '../agentStore';
import { requestSettingsTab } from '../../components/settings/settingsNav';

type HunterStatus = 'loading' | 'ready' | 'unavailable';

/** One saved persona assignment, as `persona_models` stores it. */
interface PersonaChoice {
  provider: string | null;
  model: string;
}

export interface BugHunterCardProps {
  /** Project directory passed to a manual scan; omitted for workspace-wide. */
  scopeDir?: string | null;
}

/**
 * The Bug Hunter role's saved assignment.
 *
 * The `persona_models` config slot is owned by the backend
 * (`swarm/persona_route.rs`): role -> `{ provider, model }`, with legacy bare
 * model ids still accepted. Only the key this card shows is parsed here.
 */
function bugPersonaChoice(raw: unknown): PersonaChoice | null {
  if (typeof raw !== 'string' || !raw.trim()) return null;
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown> | null;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    const entry = Object.entries(parsed).find(
      ([key]) => key.trim().toLowerCase() === 'bug',
    )?.[1];
    if (typeof entry === 'string') {
      const model = entry.trim();
      return model ? { provider: null, model } : null;
    }
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return null;
    const record = entry as Record<string, unknown>;
    const model = typeof record.model === 'string' ? record.model.trim() : '';
    if (!model) return null;
    const provider =
      typeof record.provider === 'string' && record.provider.trim()
        ? record.provider.trim().toLowerCase()
        : null;
    return { provider, model };
  } catch {
    // A hand-edited config must not break the card.
    return null;
  }
}

function personaLabel(choice: PersonaChoice | null): string {
  if (!choice) return 'Default model';
  return choice.provider ? `${choice.provider} · ${choice.model}` : choice.model;
}

/** The command is optional in web/test builds; a missing one is not an error. */
function setupFailureNotice(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error ?? '');
  if (/not found|unknown command|not registered|unavailable/i.test(message)) {
    return 'Bug Hunter setup is unavailable in this build.';
  }
  return 'Could not set up Bug Hunter.';
}

function normalizeFindings(value: unknown): BugHunterFinding[] {
  if (!Array.isArray(value)) return [];
  return value.filter(
    (entry): entry is BugHunterFinding =>
      Boolean(entry) && typeof entry === 'object' && typeof (entry as BugHunterFinding).id === 'string',
  );
}

function severityLabel(severity: BugHunterFinding['severity']): string {
  if (severity === 'critical') return 'Critical';
  if (severity === 'warning') return 'Warning';
  return 'Info';
}

export default function BugHunterCard({ scopeDir = null }: BugHunterCardProps) {
  const setOpenRoomId = useAgentWindowStore((s) => s.setOpenRoomId);
  const setView = useAgentWindowStore((s) => s.setView);
  const settingsOpen = useAgentWindowStore((s) => s.settingsOpen);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);

  const [findings, setFindings] = useState<BugHunterFinding[]>([]);
  const [status, setStatus] = useState<HunterStatus>('loading');
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [roomId, setRoomId] = useState<string | null>(null);
  const [bugModel, setBugModel] = useState<PersonaChoice | null>(null);
  const [hunterState, setHunterState] = useState<BugHunterState | null>(null);

  const load = useCallback(async (showBusy = false) => {
    if (showBusy) setBusy('refresh');
    setNotice(null);
    try {
      const list = await bugHunterList();
      setFindings(normalizeFindings(list));
      setStatus('ready');
    } catch {
      setStatus('unavailable');
    } finally {
      if (showBusy) setBusy(null);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // Read the Bug Hunter role assignment, and re-read it when Settings closes:
  // the card links into Settings → Agent, so it must not keep showing the
  // model the user just replaced. (The overlay is in this window, so a window
  // focus event never fires.)
  useEffect(() => {
    if (settingsOpen) return;
    let alive = true;
    void invoke<{ persona_models?: string }>('get_config')
      .then((config) => {
        if (alive) setBugModel(bugPersonaChoice(config?.persona_models));
      })
      .catch(() => {
        if (alive) setBugModel(null);
      });
    void bugHunterState()
      .then((state) => {
        if (alive) setHunterState(state && typeof state === 'object' ? state : null);
      })
      .catch(() => {
        if (alive) setHunterState(null);
      });
    return () => {
      alive = false;
    };
  }, [settingsOpen]);

  const active = useMemo(
    () => findings.filter((finding) => !finding.dismissed_at_ms),
    [findings],
  );

  const openAgentSettings = useCallback(() => {
    requestSettingsTab('agent');
    setSettingsOpen(true);
  }, [setSettingsOpen]);

  const openCrewSettings = useCallback(() => {
    requestSettingsTab('crew');
    setSettingsOpen(true);
  }, [setSettingsOpen]);

  const handleSetup = useCallback(async () => {
    if (busy) return;
    setBusy('setup');
    setNotice(null);
    try {
      const result = await bugHunterSetup();
      const nextRoomId = typeof result?.room_id === 'string' ? result.room_id.trim() : '';
      if (!nextRoomId) {
        setNotice('Bug Hunter did not return a room to open.');
        return;
      }
      setRoomId(nextRoomId);
      // Same navigation the rail uses for a room row.
      setOpenRoomId(nextRoomId);
      setView('rooms');
    } catch (error: unknown) {
      setNotice(setupFailureNotice(error));
    } finally {
      setBusy(null);
    }
  }, [busy, setOpenRoomId, setView]);

  const handleScan = useCallback(async () => {
    if (busy) return;
    setBusy('scan');
    setNotice(null);
    try {
      const result = await bugHunterScan(scopeDir);
      if (Array.isArray(result)) {
        setFindings(normalizeFindings(result));
        setStatus('ready');
      } else {
        await load();
      }
    } catch {
      setNotice('Scan is unavailable in this build.');
    } finally {
      setBusy(null);
    }
  }, [busy, load, scopeDir]);

  const handleDismiss = useCallback(async (id: string) => {
    if (busy) return;
    setBusy(id);
    setNotice(null);
    try {
      const result = await bugHunterDismiss(id);
      setFindings((previous) => {
        if (result && typeof result === 'object' && 'id' in result) {
          return previous.map((finding) => (finding.id === id ? (result as BugHunterFinding) : finding));
        }
        return previous.map((finding) =>
          finding.id === id ? { ...finding, dismissed_at_ms: Date.now() } : finding,
        );
      });
    } catch {
      setNotice('Could not dismiss this finding.');
    } finally {
      setBusy(null);
    }
  }, [busy]);

  const handleClear = useCallback(async () => {
    if (busy) return;
    setBusy('clear');
    setNotice(null);
    try {
      await bugHunterClear();
      setFindings([]);
      setStatus('ready');
    } catch {
      setNotice('Could not clear findings.');
    } finally {
      setBusy(null);
    }
  }, [busy]);

  return (
    <section className="haw-dash-section haw-dash-hunter" aria-label="Bug Hunter">
      <div className="haw-dash-section-head">
        <div className="haw-dash-section-title">
          <PhosphorIcon icon={BugIcon} size={15} strokeWidth={1.6} color="currentColor" />
          <h2>Bug Hunter</h2>
          {status === 'ready' && active.length > 0 ? (
            <span className="haw-dash-count">{active.length}</span>
          ) : null}
        </div>
        <div className="haw-dash-actions">
          <button
            type="button"
            className="haw-dash-icon-btn"
            aria-label="Refresh findings"
            data-tip="Refresh findings"
            disabled={busy !== null}
            onClick={() => void load(true)}
          >
            <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.8} color="currentColor" />
          </button>
          <button
            type="button"
            className="haw-dash-mini-btn"
            onClick={() => void handleScan()}
            disabled={busy !== null}
          >
            <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.9} color="currentColor" />
            {busy === 'scan' ? 'Scanning…' : 'Scan'}
          </button>
          <button
            type="button"
            className="haw-dash-mini-btn"
            onClick={() => void handleClear()}
            disabled={busy !== null || active.length === 0}
          >
            <PhosphorIcon icon={TrashIcon} size={11} strokeWidth={1.8} color="currentColor" />
            {busy === 'clear' ? 'Clearing…' : 'Clear'}
          </button>
        </div>
      </div>

      <div className="haw-dash-hunter-bar">
        <button
          type="button"
          className="haw-dash-mini-btn haw-dash-hunter-setup"
          onClick={() => void handleSetup()}
          disabled={busy !== null}
        >
          <PhosphorIcon icon={WrenchIcon} size={11} strokeWidth={1.9} color="currentColor" />
          {busy === 'setup'
            ? 'Setting up…'
            : roomId || hunterState
              ? 'Open Bug Hunter'
              : 'Set up Bug Hunter'}
        </button>
        <span className="haw-dash-hunter-model">
          <span className="haw-dash-hunter-model-label">Model</span>
          <span className="haw-dash-hunter-model-value" title={personaLabel(bugModel)}>
            {personaLabel(bugModel)}
          </span>
          <button type="button" className="haw-dash-link" onClick={openAgentSettings}>
            Agent settings
          </button>
          <button
            type="button"
            className="haw-dash-link"
            title="Turn Bug Hunter on or off in Crew settings"
            onClick={openCrewSettings}
          >
            {hunterState ? `Crew · ${hunterState.enabled ? 'on' : 'off'}` : 'Crew settings'}
          </button>
        </span>
      </div>

      {notice ? (
        <p className="haw-dash-quiet haw-dash-notice" role="status">
          {notice}
        </p>
      ) : null}

      {status === 'loading' ? (
        <p className="haw-dash-quiet" role="status">Checking for loops and errors…</p>
      ) : status === 'unavailable' ? (
        <p className="haw-dash-quiet haw-dash-unavailable">
          <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
          Bug Hunter is unavailable in this build.
        </p>
      ) : active.length === 0 ? (
        <p className="haw-dash-empty">No loops or errors detected</p>
      ) : (
        <ul className="haw-dash-findings">
          {active.map((finding) => (
            <li key={finding.id} className="haw-dash-finding" data-severity={finding.severity}>
              <div className="haw-dash-finding-head">
                <span className="haw-dash-severity" data-severity={finding.severity}>
                  {severityLabel(finding.severity)}
                </span>
                <span className="haw-dash-finding-kind">{finding.kind}</span>
                <span className="haw-dash-finding-occurrences">
                  {finding.occurrences}×
                </span>
                <button
                  type="button"
                  className="haw-dash-icon-btn haw-dash-finding-dismiss"
                  aria-label={`Dismiss ${finding.title}`}
                  data-tip="Dismiss"
                  disabled={busy !== null}
                  onClick={() => void handleDismiss(finding.id)}
                >
                  <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
                </button>
              </div>
              <div className="haw-dash-finding-title">{finding.title}</div>
              {finding.detail ? (
                <p className="haw-dash-finding-detail">{finding.detail}</p>
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
