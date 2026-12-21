import { useState, useEffect, useCallback, useMemo, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { invoke } from '@tauri-apps/api/core';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../PhosphorIcon';
import { daemonStart, daemonStatus, type DaemonStatus } from '../../../lib/api/system';
import { listPermissionRules, savePermissionRule, removePermissionRule, readRequireToolApproval, setRequireToolApproval, type PermissionRule } from '../../../lib/api/permissions';
import {
  workspaceFullAccessSet,
  workspaceRootAdd,
  workspaceRootRemove,
  workspaceRootsSnapshot,
  type WorkspaceRootRow,
  type WorkspaceRootsSnapshot,
  type WorkspaceRootAccess,
} from '../../../lib/api/workspaceRoots';
import {
  playCompletionChime,
  readCompletionNotifications,
  readCompletionSound,
  requestNotificationPermission,
  setCompletionNotifications,
  setCompletionSound,
} from '../../../lib/completionAlerts';
import { providerIsUsable, providerList, providerTest, type ProviderInfo, type ProviderTestResult } from '../../../lib/api/providers';
import { agentInstructionsGet, agentInstructionsSet, type AgentInstructions } from '../../../lib/api/instructions';
import { useHaruStore } from '../../../store/haruStore';
import { useAgentPrefs } from '../../../agent-window/prefs';
import { setConfig } from '../../../lib/api/config';
import { Loader } from '../../../packages/motion/primitives/Loader';
import {
  GearIcon as Settings02Icon,
  PlugIcon as Plug01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  XIcon as Cancel01Icon,
  TerminalWindowIcon as CommandLineIcon,
  CpuIcon,
  CheckSquareIcon as Task01Icon,
  FileCodeIcon as DocumentCodeIcon,
  MagnifyingGlassIcon,
  BugIcon,
  FolderSimpleIcon,
  TrashIcon as Delete02Icon,
} from '@phosphor-icons/react';
import { Section, GhostInput, CustomDropdown, F, SettingRow, Switch, friendlyProviderError } from '../../../packages/settings/shared';
import { Select } from '../../ui/Select';
import { DictationSettingsPanel } from '../../dictation/DictationSettingsPanel';

type PersonaKey = 'planner' | 'coder' | 'verifier' | 'reviewer' | 'research' | 'bug';

/** Provider-qualified assignment. Legacy values may have only `model`. */
interface PersonaAssignment {
  provider: string | null;
  model: string;
}
type PersonaModels = Record<string, PersonaAssignment>;

/** The backend already has a `persona_models` config slot; this is its shape. */
const PERSONA_CONFIG_KEY = 'persona_models';

/** A non-empty sentinel: Radix treats an empty value as "uncontrolled". */
const DEFAULT_PERSONA_VALUE = '__haru_default_model__';
const UNAVAILABLE_PREFIX = '__haru_unavailable__';
const SELECTION_SEPARATOR = '\u0000';
const KNOWN_PERSONA_KEYS = new Set([
  'planner',
  'coder',
  'verifier',
  'reviewer',
  'research',
  'bug',
]);

const EMPTY_ASSIGNMENT: PersonaAssignment = { provider: null, model: '' };
const EMPTY_PERSONAS: PersonaModels = {
  planner: { ...EMPTY_ASSIGNMENT },
  coder: { ...EMPTY_ASSIGNMENT },
  verifier: { ...EMPTY_ASSIGNMENT },
  reviewer: { ...EMPTY_ASSIGNMENT },
  research: { ...EMPTY_ASSIGNMENT },
  bug: { ...EMPTY_ASSIGNMENT },
};

function parseAssignment(value: unknown): PersonaAssignment | null {
  if (typeof value === 'string') {
    return { provider: null, model: value };
  }
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const record = value as Record<string, unknown>;
    const model = typeof record.model === 'string' ? record.model : '';
    const provider =
      typeof record.provider === 'string' && record.provider.trim()
        ? record.provider.trim().toLowerCase()
        : null;
    return { provider, model };
  }
  return null;
}

function parsePersonas(raw: string | undefined | null): PersonaModels {
  if (!raw) return { ...EMPTY_PERSONAS };
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown> | null;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { ...EMPTY_PERSONAS };
    }
    const next: PersonaModels = { ...EMPTY_PERSONAS };
    // Preserve any role the backend/config already knows about, including
    // future roles, so saving one row never drops another role's assignment.
    // Known roles normalize to their canonical lowercase key; unknown keys keep
    // their original spelling.
    for (const [rawKey, value] of Object.entries(parsed)) {
      const assignment = parseAssignment(value);
      if (!assignment) continue;
      const key = rawKey.trim();
      next[KNOWN_PERSONA_KEYS.has(key.toLowerCase()) ? key.toLowerCase() : key] = assignment;
    }
    return next;
  } catch {
    // A hand-edited config.toml must not empty the panel.
    return { ...EMPTY_PERSONAS };
  }
}

function encodeSelection(provider: string, model: string): string {
  return `${provider.toLowerCase()}${SELECTION_SEPARATOR}${model}`;
}

function decodeSelection(value: string): { provider: string; model: string } | null {
  const index = value.indexOf(SELECTION_SEPARATOR);
  if (index <= 0) return null;
  const provider = value.slice(0, index);
  const model = value.slice(index + SELECTION_SEPARATOR.length);
  return provider && model ? { provider, model } : null;
}

interface PersonaModelOption {
  value: string;
  label: string;
  provider: string;
  model: string;
  disabled?: boolean;
}

function providerLabel(provider: string): string {
  switch (provider) {
    case 'openai': return 'OpenAI';
    case 'anthropic': return 'Anthropic';
    case 'deepseek': return 'DeepSeek';
    case 'gemini': return 'Google Gemini';
    case 'opencode': return 'OpenCode Zen';
    case 'opencode-go': return 'OpenCode Go';
    case 'grok': return 'xAI Grok';
    case 'kimi': return 'Moonshot Kimi';
    case 'kimi-code': return 'Kimi Code';
    case 'glm': return 'Z.AI GLM';
    case 'glm-coding': return 'GLM Coding Plan';
    case 'zai-coding': return 'Z.AI Coding Plan';
    case 'commandcode': return 'Command Code';
    case 'fireworks': return 'Fireworks AI';
    case 'github-copilot': return 'GitHub Copilot';
    case 'mimo': return 'Xiaomi MiMo';
    default: return provider;
  }
}

export default function AgentTab() {
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [providersError, setProvidersError] = useState<string | null>(null);
  const [providersLoaded, setProvidersLoaded] = useState(false);
  const [personas, setPersonas] = useState<PersonaModels>(EMPTY_PERSONAS);
  const personasRef = useRef<PersonaModels>(EMPTY_PERSONAS);
  const [personasLoaded, setPersonasLoaded] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [testResults, setTestResults] = useState<Record<string, ProviderTestResult>>({});

  const loadProviders = useCallback(async () => {
    try {
      const list = await providerList();
      setProviders(list.filter((row) => Boolean(row) && providerIsUsable(row)));
      setProvidersError(null);
    } catch (e: unknown) {
      setProviders([]);
      setProvidersError(e instanceof Error ? e.message : String(e));
    } finally {
      setProvidersLoaded(true);
    }
  }, []);

  useEffect(() => {
    void loadProviders();
    invoke<{ persona_models?: string }>('get_config')
      .then((cfg) => {
        const parsed = parsePersonas(cfg?.persona_models);
        personasRef.current = parsed;
        setPersonas(parsed);
      })
      .catch(() => {
        const empty = { ...EMPTY_PERSONAS };
        personasRef.current = empty;
        setPersonas(empty);
      })
      .finally(() => setPersonasLoaded(true));
  }, [loadProviders]);

  // Written through to ~/.haru/config.toml, so a persona survives a restart
  // instead of resetting to whatever the first provider happens to be.
  const setPersona = (key: PersonaKey, assignment: PersonaAssignment) => {
    // Persist outside the state updater: React may invoke updaters more than
    // once, and a duplicated set_config write is avoidable.
    const next = { ...personasRef.current, [key]: assignment };
    personasRef.current = next;
    setPersonas(next);
    setSaveError(null);
    setConfig(PERSONA_CONFIG_KEY, JSON.stringify(next))
      .catch((e: unknown) => setSaveError(e instanceof Error ? e.message : String(e)));
  };

  const testConnection = async () => {
    setTesting(true);
    setTestResults({});
    try {
      const results = await Promise.all(
        providers.map(async (p) => {
          try {
            return [p.provider, await providerTest(p.provider)] as const;
          } catch (e: unknown) {
            return [p.provider, { ok: false, latency_ms: 0, error: e instanceof Error ? e.message : String(e) }] as const;
          }
        }),
      );
      setTestResults(Object.fromEntries(results));
    } finally {
      setTesting(false);
    }
  };

  const modelOptions = useMemo<PersonaModelOption[]>(() => {
    const options: PersonaModelOption[] = [];
    const seen = new Set<string>();
    for (const provider of providers) {
      const rawModel = provider.model || provider.default_model;
      const model = typeof rawModel === 'string' ? rawModel.trim() : '';
      if (!model) continue;
      const providerId = provider.provider.trim().toLowerCase();
      const value = encodeSelection(providerId, model);
      if (seen.has(value)) continue;
      seen.add(value);
      options.push({
        value,
        label: `${providerLabel(providerId)} — ${model}`,
        provider: providerId,
        model,
      });
    }
    return options;
  }, [providers]);

  /**
   * Resolve the saved assignment against the current provider list.
   *
   * Explicit provider+model must match exactly. A legacy bare model id is
   * resolved only when exactly one available provider exposes it; ambiguous or
   * missing ids are shown disabled so the user must pick one explicitly.
   */
  const selectionForPersona = (assignment: PersonaAssignment) => {
    const options: { value: string; label: string; disabled?: boolean }[] = [
      { value: DEFAULT_PERSONA_VALUE, label: 'Use the default model' },
      ...modelOptions,
    ];
    const model = assignment.model.trim();
    if (!model) return { value: DEFAULT_PERSONA_VALUE, options };

    if (assignment.provider) {
      const provider = assignment.provider.toLowerCase();
      const exact = modelOptions.find(
        (option) => option.provider === provider && option.model === model,
      );
      if (exact) return { value: exact.value, options };
      const value = `${UNAVAILABLE_PREFIX}provider${SELECTION_SEPARATOR}${provider}${SELECTION_SEPARATOR}${model}`;
      options.push({
        value,
        label: `${providerLabel(provider)} — ${model} — unavailable`,
        disabled: true,
      });
      return { value, options };
    }

    const matches = modelOptions.filter((option) => option.model === model);
    if (matches.length === 1) return { value: matches[0].value, options };
    const value = `${UNAVAILABLE_PREFIX}${matches.length > 1 ? 'ambiguous' : 'missing'}${SELECTION_SEPARATOR}${model}`;
    options.push({
      value,
      label:
        matches.length > 1
          ? `${model} — unavailable (choose a provider)`
          : `${model} — unavailable`,
      disabled: true,
    });
    return { value, options };
  };

  const onPersonaChange = (key: PersonaKey, value: string) => {
    if (value === DEFAULT_PERSONA_VALUE) {
      setPersona(key, { ...EMPTY_ASSIGNMENT });
      return;
    }
    if (value.startsWith(UNAVAILABLE_PREFIX)) return;
    const selection = decodeSelection(value);
    if (!selection) return;
    setPersona(key, selection);
  };

  const anyTestOk = Object.values(testResults).some((r) => r.ok);
  const anyTestRan = Object.keys(testResults).length > 0;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 32, color: 'var(--text-main)', fontFamily: F.sans }}>
      {providersLoaded && providers.length === 0 && (
        <div style={{
          padding: '12px 16px', borderRadius: 'var(--radius-input)',
          background: 'var(--bg-card)', border: '1px solid var(--border)',
          color: 'var(--text-muted)', fontSize: 'var(--font-xs)', display: 'flex', alignItems: 'center', gap: 10,
        }}>
          <PhosphorIcon icon={Plug01Icon} size={15} strokeWidth={1.5} color="var(--accent)" />
          <span>
            {providersError
              ? `Could not read your providers: ${providersError}`
              : 'Add your API keys in the '}
            {!providersError && (
              <strong style={{ color: 'var(--text-main)' }}>Providers</strong>
            )}
            {!providersError && ' tab to assign delegated-task models.'}
          </span>
        </div>
      )}

      {/* Delegated-task role routing */}
      <Section title="Delegated tasks">
        <div style={{ display: 'flex', flexDirection: 'column' }}>
          <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: F.sans, margin: '0 2px 10px', lineHeight: 1.55 }}>
            Applies only to supervised <strong>delegate_task</strong> workers:
            edit/create → Coder, verify → Verifier, pr → Reviewer, research →
            Researcher, bug → Bug Hunter. The main session and the synchronous
            delegate tool keep your current model. Planner is saved but not
            applied yet.
          </p>
          {([
            { key: 'planner', label: 'Planner Agent', desc: 'Saved for future planner routing. Not applied yet — planning uses your session model.', icon: Settings02Icon, applied: false },
            { key: 'coder', label: 'Coder Agent', desc: 'Applied to supervised edit/create workers.', icon: DocumentCodeIcon, applied: true },
            { key: 'verifier', label: 'Verifier Agent', desc: 'Applied to supervised verify workers.', icon: CpuIcon, applied: true },
            { key: 'reviewer', label: 'Reviewer Agent', desc: 'Applied to supervised pr review workers.', icon: Task01Icon, applied: true },
            { key: 'research', label: 'Researcher', desc: 'Applied to supervised research workers.', icon: MagnifyingGlassIcon, applied: true },
            { key: 'bug', label: 'Bug Hunter', desc: 'Applied to Bug Hunter runs and supervised bug workers.', icon: BugIcon, applied: true },
          ] as { key: PersonaKey; label: string; desc: string; icon: typeof Settings02Icon; applied: boolean }[]).map((agent) => {
            const selection = selectionForPersona(personas[agent.key] ?? EMPTY_ASSIGNMENT);
            return (
              <div
                key={agent.key}
                style={{
                  display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12,
                  padding: '14px 8px',
                  borderBottom: '1px solid var(--border-subtle, var(--overlay-hover))',
                  borderRadius: '6px', transition: 'background 0.15s ease',
                  opacity: agent.applied ? 1 : 0.72,
                }}
                onMouseEnter={(e) => (e.currentTarget.style.background = 'var(--overlay-hover)')}
                onMouseLeave={(e) => (e.currentTarget.style.background = 'transparent')}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
                  <div style={{
                    width: 32, height: 32, borderRadius: '6px',
                    background: 'var(--bg-card)', border: '1px solid var(--border)',
                    display: 'flex', alignItems: 'center', justifyContent: 'center',
                    color: agent.applied ? 'var(--accent)' : 'var(--text-muted)', flexShrink: 0,
                  }}>
                    <PhosphorIcon icon={agent.icon} size={15} strokeWidth={1.5} color="currentColor" />
                  </div>
                  <div style={{ minWidth: 0 }}>
                    <div style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>
                      {agent.label}
                      {!agent.applied && (
                        <span style={{
                          marginLeft: 7, padding: '1px 6px', borderRadius: 4,
                          background: 'var(--overlay-hover)', color: 'var(--text-faint)',
                          fontSize: 'var(--font-3xs)', fontWeight: 500,
                        }}>
                          Not applied
                        </span>
                      )}
                    </div>
                    <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', marginTop: 2 }}>{agent.desc}</div>
                  </div>
                </div>

                <CustomDropdown
                  value={selection.value}
                  onChange={(v) => onPersonaChange(agent.key, v)}
                  options={selection.options}
                  placeholder="Use the default model"
                  disabled={!agent.applied}
                />
              </div>
            );
          })}
          <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, margin: '10px 2px 0', lineHeight: 1.5 }}>
            {personasLoaded
              ? 'Saved with your Haru config. A blocked or retired provider/model stays visible as unavailable until you pick a replacement.'
              : 'Reading your saved assignments…'}
          </p>
          {saveError && (
            <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--error)', fontFamily: F.sans, margin: '4px 2px 0' }}>
              Could not save: {saveError}
            </p>
          )}
        </div>
      </Section>

      {/* Connection verification */}
      <Section title="Live Connection Verification">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
              <div style={{
                width: 32, height: 32, borderRadius: '6px',
                background: 'var(--bg-card)', border: '1px solid var(--border)',
                display: 'flex', alignItems: 'center', justifyContent: 'center',
                color: 'var(--accent)', flexShrink: 0,
              }}>
                <PhosphorIcon icon={Plug01Icon} size={15} strokeWidth={1.5} color="currentColor" />
              </div>
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>Test provider endpoints</div>
                <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', marginTop: 2 }}>
                  Calls each configured provider and reports the real latency
                </div>
              </div>
            </div>
            <button
              onClick={() => void testConnection()}
              disabled={testing || providers.length === 0}
              style={{
                background: 'var(--bg-card)',
                color: 'var(--text-main)', border: '1px solid var(--border)', borderRadius: '6px',
                padding: '7px 14px', fontSize: 'var(--font-xs)', fontWeight: 500,
                cursor: testing || providers.length === 0 ? 'default' : 'pointer',
                opacity: testing || providers.length === 0 ? 0.6 : 1, transition: 'all 0.15s ease',
                display: 'flex', alignItems: 'center', gap: 7,
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.borderColor = 'var(--accent)';
                e.currentTarget.style.color = 'var(--accent)';
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.borderColor = 'var(--border)';
                e.currentTarget.style.color = 'var(--text-main)';
              }}
            >
              {testing ? <Loader size={3} /> : null}
              {testing ? 'Testing…' : 'Test connection'}
            </button>
          </div>

          <AnimatePresence>
            {anyTestRan && (
              <motion.div
                initial={{ opacity: 0, height: 0 }}
                animate={{ opacity: 1, height: 'auto' }}
                exit={{ opacity: 0, height: 0 }}
                style={{
                  display: 'flex', flexDirection: 'column', gap: 4,
                  color: anyTestOk ? 'var(--success)' : 'var(--error)',
                  marginTop: 4,
                }}
              >
                {providers.map((p) => {
                  const r = testResults[p.provider];
                  return (
                    <div
                      key={p.provider}
                      style={{
                        display: 'flex', alignItems: 'center', gap: 8,
                        padding: '8px 12px', borderRadius: '6px',
                        background: 'var(--bg-card)', border: '1px solid var(--border)',
                        fontSize: 'var(--font-xs)',
                      }}
                    >
                      <PhosphorIcon
                        icon={r?.ok ? CheckmarkCircle01Icon : Cancel01Icon}
                        size={13}
                        color="currentColor"
                      />
                      <span style={{ fontFamily: F.mono, color: 'var(--text-main)' }}>
                        {providerLabel(p.provider)}
                      </span>
                      <span style={{ flex: 1, fontFamily: F.sans, color: 'var(--text-muted)', minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                        {r
                          ? r.ok
                            ? `${r.latency_ms}ms · ${r.model_count ?? 0} models`
                            : friendlyProviderError(r.error || 'failed')
                          : 'not tested'}
                      </span>
                    </div>
                  );
                })}
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </Section>

      <AgentInstructionsSection />

      {/* The "Default container image" and "Research depth" dropdowns that used
          to sit here were removed: both only ever moved local component state,
          no backend command or config key reads either value, and a control that
          cannot change anything is worse than an absent one. They belong back the
          moment the harness reads them. */}

      <DaemonSection />

      <PlanApprovalSection />

      <PermissionsSection />

      <WorkspaceAccessSection />

      <CompletionSection />

      <Section title="Dictation">
        <DictationSettingsPanel />
      </Section>
    </div>
  );
}

/* --- Daemon --- */
function DaemonSection() {
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await daemonStatus());
      setError(null);
    } catch (e: unknown) {
      setStatus(null);
      setError(e instanceof Error ? e.message : 'Failed to query daemon status');
    }
  }, []);

  useEffect(() => { refresh(); }, [refresh]);

  const handleStart = async () => {
    setStarting(true);
    setError(null);
    try {
      setStatus(await daemonStart(4318));
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to start daemon');
    } finally {
      setStarting(false);
    }
  };

  const running = !!status?.running;

  return (
    <Section title="Remote API server">
      <div
        style={{
          display: 'flex', alignItems: 'center', justifyContent: 'space-between',
          padding: '14px 8px', borderBottom: '1px solid var(--border-subtle, var(--overlay-hover))',
          borderRadius: '6px', transition: 'background 0.15s ease',
        }}
        onMouseEnter={(e) => (e.currentTarget.style.background = 'var(--overlay-hover)')}
        onMouseLeave={(e) => (e.currentTarget.style.background = 'transparent')}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
          <div style={{
            width: 32, height: 32, borderRadius: '6px',
            background: 'var(--bg-card)', border: '1px solid var(--border)',
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            color: 'var(--accent)',
          }}>
            <PhosphorIcon icon={CommandLineIcon} size={15} strokeWidth={1.5} color="currentColor" />
          </div>
          <div>
            <div style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>Start remote API server</div>
            <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', marginTop: 2 }}>
              {status
                ? (running
                    ? `Running — ${status.listen_addr} · ${status.active_sessions} active session${status.active_sessions === 1 ? '' : 's'}`
                    : 'Stopped')
                : 'Stopped'}
            </div>
          </div>
        </div>
        <button
          onClick={handleStart}
          disabled={starting || running}
          style={{
            background: running ? 'var(--diff-added)' : 'var(--bg-card)',
            color: running ? 'var(--success)' : 'var(--text-main)',
            border: running ? '1px solid color-mix(in srgb, var(--success) 32%, transparent)' : '1px solid var(--border)',
            borderRadius: '6px', padding: '7px 14px', fontSize: 'var(--font-xs)', fontWeight: 500,
            cursor: running ? 'default' : 'pointer', opacity: starting ? 0.6 : 1,
            transition: 'all 0.15s ease',
          }}
          onMouseEnter={(e) => {
            if (!running) { e.currentTarget.style.borderColor = 'var(--accent)'; e.currentTarget.style.color = 'var(--accent)'; }
          }}
          onMouseLeave={(e) => {
            if (!running) { e.currentTarget.style.borderColor = 'var(--border)'; e.currentTarget.style.color = 'var(--text-main)'; }
          }}
        >
          {starting ? 'Starting…' : running ? 'Running' : 'Start daemon'}
        </button>
      </div>

      <AnimatePresence>
        {error && (
          <motion.div
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: 'auto' }}
            exit={{ opacity: 0, height: 0 }}
            style={{
              padding: '10px 14px', borderRadius: '6px', fontSize: 'var(--font-xs)', marginTop: 4,
              background: 'var(--diff-removed)', border: '1px solid color-mix(in srgb, var(--error) 28%, transparent)',
              color: 'var(--error)', display: 'flex', alignItems: 'center', gap: 8,
            }}
          >
            <PhosphorIcon icon={Cancel01Icon} size={14} color="currentColor" />
            <span>{error}</span>
          </motion.div>
        )}
      </AnimatePresence>
      <p style={{ margin: '10px 2px 0', fontSize: 'var(--font-xs)', color: 'var(--text-dim)', lineHeight: 1.6 }}>
        Every data route requires a paired client token. Create and revoke tokens in Settings &gt; Remote.
      </p>
    </Section>
  );
}

/* --- Completion alerts --- */
function CompletionSection() {
  const [sound, setSound] = useState(() => readCompletionSound());
  const [notifications, setNotifications] = useState(() => readCompletionNotifications());
  const [hint, setHint] = useState<string | null>(null);

  return (
    <Section title="Completion Alerts">
      <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
        <SettingRow
          label="Completion sound"
          hint="A short chime when a run finishes, with a lower tone on failure."
        >
          <Switch
            on={sound}
            label="Completion sound"
            onToggle={() => {
              const next = !sound;
              setSound(next);
              setCompletionSound(next);
              if (next) playCompletionChime(true);
            }}
          />
        </SettingRow>
        <SettingRow
          label="Notifications"
          hint="An in-app toast, plus a desktop notification when Aleph is in the background. Enabling asks for permission."
        >
          <Switch
            on={notifications}
            label="Completion notifications"
            onToggle={() => {
              const next = !notifications;
              setNotifications(next);
              setCompletionNotifications(next);
              setHint(null);
              if (!next) return;
              void requestNotificationPermission().then((permission) => {
                setHint(
                  permission === 'granted'
                    ? 'Desktop notifications are on.'
                    : permission === 'denied'
                      ? 'Notifications are blocked by the webview; in-app toasts still work.'
                      : permission === 'unsupported'
                        ? 'Desktop notifications are unavailable here; in-app toasts still work.'
                        : 'Permission was not granted; in-app toasts still work.',
                );
              });
            }}
          />
        </SettingRow>
        {hint && (
          <div style={{ padding: '0 16px 12px', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
            {hint}
          </div>
        )}
      </div>
    </Section>
  );
}

/* --- Plan approval --- */
function PlanApprovalSection() {
  const autoApprovePlans = useAgentPrefs((s) => s.autoApprovePlans);
  const setAutoApprovePlans = useAgentPrefs((s) => s.setAutoApprovePlans);
  return (
    <Section title="Plan Approval">
      <SettingRow
        label="Always approve plans"
        hint="When a plan-first task pauses with a drafted plan, approve it once automatically and keep going. Destructive or security-sensitive plans still ask, and a Stop always wins."
      >
        <Switch
          on={autoApprovePlans}
          label="Always approve plans"
          onToggle={() => setAutoApprovePlans(!autoApprovePlans)}
        />
      </SettingRow>
    </Section>
  );
}

/* --- Permission rules --- */
function PermissionsSection() {
  const [rules, setRules] = useState<PermissionRule[]>([]);
  const [action, setAction] = useState('');
  const [resource, setResource] = useState('');
  const [effect, setEffect] = useState<'allow' | 'deny'>('allow');
  const [error, setError] = useState<string | null>(null);
  const [requireApproval, setRequireApproval] = useState(() => readRequireToolApproval());

  const load = useCallback(async () => {
    try {
      setRules(await listPermissionRules());
      setError(null);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to load permission rules');
    }
  }, []);

  useEffect(() => { load(); }, [load]);

  const handleSave = async () => {
    if (!action.trim() || !resource.trim()) return;
    setError(null);
    try {
      await savePermissionRule(action.trim(), resource.trim(), effect);
      setAction('');
      setResource('');
      await load();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to save rule');
    }
  };

  const handleDelete = async (r: PermissionRule) => {
    setError(null);
    try {
      await removePermissionRule(r.action, r.resource);
      await load();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to remove rule');
    }
  };

  return (
    <Section title="Permission Rules">
      <SettingRow
        label="Allow tools without asking"
        hint="On by default: file edits, commands and Code Mode run without a prompt. Turn off to review each action. Blocked commands, the workspace sandbox and deny rules always apply."
      >
        <Switch
          on={!requireApproval}
          label="Allow tools without asking"
          onToggle={() => {
            const next = !requireApproval;
            setRequireApproval(next);
            setError(null);
            void setRequireToolApproval(next).catch((e: unknown) => {
              setError(e instanceof Error ? e.message : 'Failed to update the approval policy');
            });
          }}
        />
      </SettingRow>
      <div
        style={{
          display: 'flex', flexDirection: 'column', gap: 10,
          padding: '14px 8px', borderBottom: '1px solid var(--border-subtle, var(--overlay-hover))',
          borderRadius: '6px',
        }}
      >
        <div style={{ display: 'flex', gap: 8, alignItems: 'flex-end' }}>
          <div style={{ flex: 1 }}>
            <GhostInput label="Action" value={action} onChange={setAction} placeholder="run_command" />
          </div>
          <div style={{ flex: 1 }}>
            <GhostInput label="Resource" value={resource} onChange={setResource} placeholder="*" />
          </div>
          <Select
            ariaLabel="Rule effect"
            value={effect}
            onChange={(value) => setEffect(value as 'allow' | 'deny')}
            options={[
              { value: 'allow', label: 'Allow' },
              { value: 'deny', label: 'Deny' },
            ]}
            style={{ width: 104, flexShrink: 0 }}
          />
          <button
            onClick={handleSave}
            disabled={!action.trim() || !resource.trim()}
            style={{
              padding: '8px 14px', borderRadius: '6px', border: 'none',
              background: 'var(--text-main)', color: 'var(--bg-base)',
              fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 500,
              cursor: action.trim() && resource.trim() ? 'pointer' : 'default',
              opacity: action.trim() && resource.trim() ? 1 : 0.4,
              flexShrink: 0, transition: 'opacity 0.15s',
            }}
          >
            Save
          </button>
        </div>

        {error && (
          <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--error)' }}>{error}</div>
        )}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {rules.length === 0 && (
            <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
              No permission rules yet.
            </div>
          )}
          {rules.map((r, idx) => (
            <div
              key={`${r.action}-${r.resource}-${idx}`}
              style={{
                display: 'flex', alignItems: 'center', gap: 10,
                padding: '8px 12px', borderRadius: 'var(--radius-input)',
                background: 'var(--bg-card)', border: '1px solid var(--border)',
              }}
            >
              <span style={{
                fontSize: 'var(--font-3xs)', fontFamily: F.mono, padding: '1px 6px', borderRadius: 'var(--radius-pill)',
                background: r.effect === 'allow' ? 'color-mix(in srgb, var(--success) 12%, transparent)' : 'color-mix(in srgb, var(--error) 12%, transparent)',
                color: r.effect === 'allow' ? 'var(--success)' : 'var(--error)', letterSpacing: '0.04em',
                textTransform: 'uppercase' as const, flexShrink: 0,
              }}>
                {r.effect}
              </span>
              <span style={{ fontSize: 'var(--font-2xs)', fontFamily: F.mono, color: 'var(--text-main)', flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {r.action}
              </span>
              <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flexShrink: 0 }}>
                {r.resource}
              </span>
              <button
                onClick={() => handleDelete(r)}
                title="Delete rule"
                style={{
                  padding: 3, borderRadius: 4, border: 'none',
                  background: 'transparent', color: 'var(--text-dim)', cursor: 'pointer',
                  transition: 'color 0.2s', flexShrink: 0,
                }}
                onMouseEnter={e => e.currentTarget.style.color = 'var(--error)'}
                onMouseLeave={e => e.currentTarget.style.color = 'var(--text-dim)'}
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.2} color="currentColor" />
              </button>
            </div>
          ))}
        </div>
      </div>
    </Section>
  );
}

/* --- Workspace folders --- */
const EMPTY_WORKSPACE_ROOTS: WorkspaceRootsSnapshot = { roots: [], full_access: false };

/** A transport mock or an older backend may answer nothing; never crash on it. */
function normalizeWorkspaceRoots(
  value: WorkspaceRootsSnapshot | null | undefined,
): WorkspaceRootsSnapshot {
  return {
    roots: Array.isArray(value?.roots) ? value.roots : [],
    full_access: Boolean(value?.full_access),
  };
}

function WorkspaceAccessSection() {
  const [snapshot, setSnapshot] = useState<WorkspaceRootsSnapshot>(EMPTY_WORKSPACE_ROOTS);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [confirmFull, setConfirmFull] = useState(false);

  const load = useCallback(async () => {
    try {
      setSnapshot(normalizeWorkspaceRoots(await workspaceRootsSnapshot()));
      setError(null);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Failed to load workspace folders');
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const run = async (work: () => Promise<WorkspaceRootsSnapshot>) => {
    setBusy(true);
    try {
      setSnapshot(normalizeWorkspaceRoots(await work()));
      setError(null);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : 'Workspace folder change failed');
    } finally {
      setBusy(false);
    }
  };

  const addFolder = async () => {
    const picked = await openDialog({
      directory: true,
      multiple: false,
      title: 'Add a folder agents can access',
    });
    if (typeof picked !== 'string') return;
    await run(() => workspaceRootAdd(picked, 'read'));
  };

  const setAccess = (row: WorkspaceRootRow, access: WorkspaceRootAccess) =>
    run(() => workspaceRootAdd(row.path, access));

  const remove = (row: WorkspaceRootRow) => run(() => workspaceRootRemove(row.id));

  const toggleFull = (enabled: boolean) => {
    if (enabled && !confirmFull) {
      setConfirmFull(true);
      return;
    }
    setConfirmFull(false);
    void run(() => workspaceFullAccessSet(enabled));
  };

  return (
    <Section title="Workspace Folders">
      <SettingRow
        label="Full filesystem access"
        hint="Let agents read and write anywhere on this computer. Hard-blocked system and credential paths still apply to commands. Prefer adding a folder below."
      >
        <Switch
          on={snapshot.full_access}
          label="Full filesystem access"
          onToggle={() => toggleFull(!snapshot.full_access)}
        />
      </SettingRow>

      {confirmFull && !snapshot.full_access && (
        <div
          style={{
            display: 'flex', alignItems: 'center', gap: 10, padding: '10px 12px', margin: '4px 0',
            borderRadius: 'var(--radius-input)', background: 'var(--diff-removed)',
            border: '1px solid color-mix(in srgb, var(--error) 28%, transparent)',
          }}
        >
          <span style={{ flex: 1, fontSize: 'var(--font-2xs)', color: 'var(--text-main)', lineHeight: 1.5 }}>
            This removes the folder boundary for every agent and bot on this computer. Enable it only if you
            trust the work they run.
          </span>
          <button
            onClick={() => toggleFull(true)}
            style={{
              padding: '6px 12px', borderRadius: 6, border: 'none', background: 'var(--error)',
              color: 'var(--bg-base)', fontSize: 'var(--font-2xs)', fontWeight: 600, cursor: 'pointer',
            }}
          >
            Enable
          </button>
          <button
            onClick={() => setConfirmFull(false)}
            style={{
              padding: '6px 12px', borderRadius: 6, border: '1px solid var(--border)',
              background: 'transparent', color: 'var(--text-main)', fontSize: 'var(--font-2xs)', cursor: 'pointer',
            }}
          >
            Cancel
          </button>
        </div>
      )}

      <div style={{ display: 'flex', flexDirection: 'column', gap: 10, padding: '14px 8px', borderRadius: '6px' }}>
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 12, minWidth: 0 }}>
            <div style={{
              width: 32, height: 32, borderRadius: '6px', background: 'var(--bg-card)',
              border: '1px solid var(--border)', display: 'flex', alignItems: 'center',
              justifyContent: 'center', color: 'var(--accent)', flexShrink: 0,
            }}>
              <PhosphorIcon icon={FolderSimpleIcon} size={15} strokeWidth={1.5} color="currentColor" />
            </div>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>Extra folders</div>
              <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', marginTop: 2 }}>
                Agents can read, edit or run in these folders in addition to the project.
              </div>
            </div>
          </div>
          <button
            onClick={() => void addFolder()}
            disabled={busy}
            style={{
              background: 'var(--bg-card)', color: 'var(--text-main)', border: '1px solid var(--border)',
              borderRadius: '6px', padding: '7px 14px', fontSize: 'var(--font-xs)', fontWeight: 500,
              cursor: busy ? 'default' : 'pointer', opacity: busy ? 0.6 : 1, flexShrink: 0,
            }}
          >
            Add folder
          </button>
        </div>

        {snapshot.roots.length === 0 ? (
          <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
            No extra folders. Agents stay inside the project.
          </div>
        ) : (
          snapshot.roots.map((row) => (
            <div
              key={row.id}
              style={{
                display: 'flex', alignItems: 'center', gap: 10, padding: '8px 12px',
                borderRadius: 'var(--radius-input)', background: 'var(--bg-card)', border: '1px solid var(--border)',
              }}
            >
              <span
                title={row.path}
                style={{
                  flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  fontSize: 'var(--font-2xs)', fontFamily: F.mono, color: 'var(--text-main)',
                }}
              >
                {row.path}
              </span>
              <Select
                ariaLabel={`Access for ${row.path}`}
                value={row.access}
                onChange={(value) => void setAccess(row, value as WorkspaceRootAccess)}
                options={[
                  { value: 'read', label: 'Read' },
                  { value: 'write', label: 'Write' },
                  { value: 'exec', label: 'Run' },
                ]}
                style={{ width: 104, flexShrink: 0 }}
              />
              <button
                onClick={() => void remove(row)}
                title="Remove folder"
                style={{
                  padding: 3, borderRadius: 4, border: 'none', background: 'transparent',
                  color: 'var(--text-dim)', cursor: 'pointer', flexShrink: 0,
                }}
                onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--error)'; }}
                onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.2} color="currentColor" />
              </button>
            </div>
          ))
        )}

        {error && (
          <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--error)' }}>{error}</div>
        )}

        <p style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans, margin: '2px', lineHeight: 1.5 }}>
          Read lists and opens files; Write edits them; Run executes commands with that folder as the working
          directory. Changes apply to new tool calls immediately. Bots, sub-agents and rooms see the same list.
        </p>
      </div>
    </Section>
  );
}

const SUBAGENT_ROLES: { id: string; label: string; hint: string }[] = [
  { id: 'default', label: 'All Sub-Agents (fallback)', hint: 'Applied when a sub-agent role has no specific override.' },
  { id: 'delegate', label: 'Inline Delegate', hint: 'Synchronous sub-agent spawned via delegate tool.' },
  { id: 'pr', label: 'PR Reviewer', hint: 'Background PR review agent (/pr or delegate_task kind="pr").' },
  { id: 'bug', label: 'Bug Hunter', hint: 'Reproduction and bug-fix agent (/bug or delegate_task kind="bug").' },
];

function AgentInstructionsSection() {
  const currentProject = useHaruStore((s) => s.currentProject);
  const projectDir = currentProject?.path ?? null;
  const [data, setData] = useState<AgentInstructions>({ main: '', subagents: {} });
  const [subRole, setSubRole] = useState('default');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    void agentInstructionsGet(projectDir)
      .then((res) => {
        if (!alive) return;
        setData({ main: res.main ?? '', subagents: res.subagents ?? {} });
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [projectDir]);

  const handleSave = async () => {
    setSaving(true);
    setStatus(null);
    try {
      const saved = await agentInstructionsSet(data, projectDir);
      setData({ main: saved.main ?? '', subagents: saved.subagents ?? {} });
      setStatus(projectDir ? 'Saved to .haru/instructions.json' : 'Saved global instructions');
    } catch (e: unknown) {
      setStatus(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const activeSubMeta = SUBAGENT_ROLES.find((r) => r.id === subRole) ?? SUBAGENT_ROLES[0];
  const subValue = data.subagents[subRole] ?? '';

  return (
    <Section title="Agent & Sub-Agent Instructions">
      <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
        <p style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: F.sans, lineHeight: 1.5, margin: 0 }}>
          Customize system prompt instructions injected into Aleph&apos;s main agent loop and delegated sub-agents
          {projectDir ? ' for this workspace (.haru/instructions.json).' : ' globally.'}
        </p>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <label
            htmlFor="haru-main-agent-instructions"
            style={{ fontSize: 'var(--font-xs)', fontWeight: 500, color: 'var(--text-main)', fontFamily: F.sans }}
          >
            Main Agent Instructions
          </label>
          <textarea
            id="haru-main-agent-instructions"
            rows={4}
            disabled={loading}
            value={data.main}
            placeholder="Example: Always write Vitest unit tests before finishing UI changes. Keep CSS strictly tokenized..."
            onChange={(e) => setData((prev) => ({ ...prev, main: e.target.value }))}
            style={{
              width: '100%',
              resize: 'vertical',
              padding: '9px 11px',
              borderRadius: 'var(--radius-input)',
              border: '1px solid var(--border)',
              background: 'var(--bg-surface)',
              color: 'var(--text-main)',
              fontFamily: F.sans,
              fontSize: 'var(--font-xs)',
              lineHeight: 1.5,
              outline: 'none',
            }}
          />
        </div>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
            <label
              htmlFor="haru-subagent-instructions"
              style={{ fontSize: 'var(--font-xs)', fontWeight: 500, color: 'var(--text-main)', fontFamily: F.sans }}
            >
              Sub-Agent Instructions
            </label>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4 }}>
              {SUBAGENT_ROLES.map((role) => {
                const active = role.id === subRole;
                return (
                  <button
                    key={role.id}
                    type="button"
                    onClick={() => setSubRole(role.id)}
                    style={{
                      padding: '3px 9px',
                      borderRadius: 'var(--radius-pill)',
                      border: `1px solid ${active ? 'var(--border-accent)' : 'var(--border)'}`,
                      background: active ? 'var(--accent-soft)' : 'transparent',
                      color: active ? 'var(--accent)' : 'var(--text-dim)',
                      fontSize: 'var(--font-3xs)',
                      fontFamily: F.sans,
                      fontWeight: active ? 600 : 400,
                      cursor: 'pointer',
                    }}
                  >
                    {role.label}
                  </button>
                );
              })}
            </div>
          </div>
          <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
            {activeSubMeta.hint}
          </span>
          <textarea
            id="haru-subagent-instructions"
            rows={3}
            disabled={loading}
            value={subValue}
            placeholder={`Custom instructions for ${activeSubMeta.label}...`}
            onChange={(e) => {
              const val = e.target.value;
              setData((prev) => ({
                ...prev,
                subagents: { ...prev.subagents, [subRole]: val },
              }));
            }}
            style={{
              width: '100%',
              resize: 'vertical',
              padding: '9px 11px',
              borderRadius: 'var(--radius-input)',
              border: '1px solid var(--border)',
              background: 'var(--bg-surface)',
              color: 'var(--text-main)',
              fontFamily: F.sans,
              fontSize: 'var(--font-xs)',
              lineHeight: 1.5,
              outline: 'none',
            }}
          />
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <button
            type="button"
            disabled={loading || saving}
            onClick={() => void handleSave()}
            style={{
              padding: '7px 14px',
              borderRadius: 7,
              border: 'none',
              background: 'var(--accent)',
              color: 'var(--accent-fg)',
              fontFamily: F.sans,
              fontSize: 'var(--font-xs)',
              fontWeight: 600,
              cursor: saving ? 'wait' : 'pointer',
            }}
          >
            {saving ? 'Saving…' : 'Save instructions'}
          </button>
          {status && (
            <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
              {status}
            </span>
          )}
        </div>
      </div>
    </Section>
  );
}
