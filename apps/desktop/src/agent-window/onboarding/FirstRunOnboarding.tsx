import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { motion, useReducedMotion } from 'framer-motion';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowLeftIcon as ArrowLeft01Icon,
  CheckIcon as Check01Icon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { BotAvatar, avatarImageSrc, crewPurpleAvatars } from '../../components/BotAvatar';
import { ProviderMark } from '../../components/settings/ProviderMark';
import { THEMES } from '../../lib/theme/themes';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { useAgentPrefs } from '../prefs';
import {
  providerDiscoverLocal,
  providerSet,
  type LocalProviderDetection,
  type ProviderInfo,
} from '../../lib/api/providers';
import { botCreate, botList, botUpdate } from '../../lib/api/bots';
import { SETUP_STEPS, setupStepSet } from '../../lib/setupState';
import { resolveDefaultWorkspaceDir } from '../canvas/defaultWorkspace';
import FirstRunProviderSetup from './FirstRunProviderSetup';
import {
  firstRunProviderLabel,
  hasUsableProvider,
  usableProviderRow,
} from './firstRunProvider';
import type { FirstRunOnboardingStep } from './useFirstRunProviderGate';
import './first-run-provider.css';

const STEPS: { id: FirstRunOnboardingStep; label: string }[] = [
  { id: 'theme', label: 'Theme' },
  { id: 'model', label: 'Model' },
  { id: 'crew', label: 'Crew' },
  { id: 'ready', label: 'Ready' },
];

const EASE = [0.16, 1, 0.3, 1] as const;

const CREW_ROLE_PRESETS = [
  {
    id: 'orchestrator',
    label: 'Orchestrator',
    summary: 'Runs work and delegates to other crew members',
    persona:
      'Your default crew lead. Handles other crew members or talks with you directly.',
  },
  {
    id: 'builder',
    label: 'Builder',
    summary: 'Implements features and fixes with verification',
    persona:
      'Implements features and fixes in the workspace. Plans small steps, edits carefully, verifies with concrete checks and reports evidence.',
  },
  {
    id: 'researcher',
    label: 'Researcher',
    summary: 'Investigates code and architecture first',
    persona:
      'Investigates code, architecture, dependencies and documentation before proposing changes. Returns concise findings with file references.',
  },
  {
    id: 'reviewer',
    label: 'Reviewer',
    summary: 'Reviews diffs for defects and missing tests',
    persona:
      'Reviews changes for correctness, regressions, security issues and missing tests. Reports actionable findings with file and line references.',
  },
  {
    id: 'bug-hunter',
    label: 'Bug Hunter',
    summary: 'Reproduces failures and adds regression tests',
    persona:
      'Reproduces failures with exact commands, isolates root causes, adds regression tests and makes minimal verified fixes.',
  },
] as const;

export interface FirstRunOnboardingProps {
  providers: readonly ProviderInfo[];
  loading?: boolean;
  loadFailed?: boolean;
  onConnected: () => void;
  onSkip: () => void;
  onContinue: () => void;
  onRetry: () => void;
  onOpenSettings: () => void;
  sharing?: boolean;
  onSharingChange?: (enabled: boolean) => void;
  initialStep?: FirstRunOnboardingStep;
}

function errorText(cause: unknown, fallback: string): string {
  if (cause instanceof Error && cause.message.trim()) return cause.message;
  if (typeof cause === 'string' && cause.trim()) return cause;
  return fallback;
}

/**
 * Stepped first-run onboarding on a plain full-screen surface: theme, model
 * provider (with local model auto-detection), the first orchestrator Crew
 * member, then a final review. Each step writes its setup marker so a restart
 * resumes where the person left off.
 */
export default function FirstRunOnboarding({
  providers,
  loading = false,
  loadFailed = false,
  onConnected,
  onSkip,
  onContinue,
  onRetry,
  onOpenSettings,
  sharing = false,
  onSharingChange,
  initialStep = 'theme',
}: FirstRunOnboardingProps) {
  const reduceMotion = useReducedMotion();
  const [step, setStep] = useState<FirstRunOnboardingStep>(initialStep);

  useEffect(() => {
    setStep(initialStep);
  }, [initialStep]);

  const stepIndex = Math.max(0, STEPS.findIndex((entry) => entry.id === step));

  // ── Theme step ──────────────────────────────────────────────────────────
  const themeMode = useStore((s) => s.themeMode);
  const activeThemeId = useStore((s) => s.theme);
  const darkThemeId = useStore((s) => s.darkThemeId);
  const lightThemeId = useStore((s) => s.lightThemeId);
  const setThemeMode = useStore((s) => s.setThemeMode);
  const setDarkTheme = useStore((s) => s.setDarkTheme);
  const setLightTheme = useStore((s) => s.setLightTheme);
  const activeThemeEntry = THEMES.find((entry) => entry.id === activeThemeId);
  const effectiveMode: 'dark' | 'light' =
    activeThemeEntry?.mode ?? (themeMode === 'light' ? 'light' : 'dark');
  const visibleThemes = useMemo(
    () => THEMES.filter((entry) => entry.mode === effectiveMode),
    [effectiveMode],
  );
  const selectedThemeId =
    effectiveMode === 'light' ? lightThemeId : darkThemeId;

  const chooseTheme = (id: string) => {
    const entry = THEMES.find((theme) => theme.id === id);
    if (!entry) return;
    if (entry.mode === 'dark') {
      setDarkTheme(id);
      if (themeMode === 'light') setThemeMode('dark');
    } else {
      setLightTheme(id);
      if (themeMode === 'dark') setThemeMode('light');
    }
  };

  // ── Model step + local model detection ──────────────────────────────────
  const [localDetections, setLocalDetections] = useState<LocalProviderDetection[]>([]);
  const [localModels, setLocalModels] = useState<Record<string, string>>({});
  const [localLoading, setLocalLoading] = useState(false);
  const [localBusy, setLocalBusy] = useState<string | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [localNotice, setLocalNotice] = useState<string | null>(null);
  const localAutoUsed = useRef(false);

  const scanLocal = useCallback(async () => {
    setLocalLoading(true);
    setLocalError(null);
    try {
      const rows = await providerDiscoverLocal();
      const list = Array.isArray(rows) ? rows : [];
      setLocalDetections(list);
      setLocalModels((previous) => {
        const next = { ...previous };
        for (const detection of list) {
          const first = detection.models[0]?.id;
          if (first && !next[detection.provider]) next[detection.provider] = first;
        }
        return next;
      });
    } catch {
      setLocalDetections([]);
      setLocalError('Could not scan local model servers.');
    } finally {
      setLocalLoading(false);
    }
  }, []);

  useEffect(() => {
    if (step !== 'model') return;
    void scanLocal();
  }, [step, scanLocal]);

  const connectLocal = useCallback(
    async (detection: LocalProviderDetection, model: string) => {
      if (!model || localBusy) return;
      setLocalBusy(detection.provider);
      setLocalError(null);
      try {
        await providerSet(detection.provider, undefined, detection.base_url, model);
        setLocalNotice(`Using ${detection.label} · ${model}`);
        onConnected();
      } catch (cause) {
        setLocalError(errorText(cause, `Could not connect ${detection.label}.`));
      } finally {
        setLocalBusy(null);
      }
    },
    [localBusy, onConnected],
  );

  // Auto-wire the first local server when no provider is connected yet.
  useEffect(() => {
    if (step !== 'model' || localLoading || localAutoUsed.current) return;
    if (usableProviderRow(providers)) return;
    const first = localDetections[0];
    if (!first) return;
    const model = localModels[first.provider] ?? first.models[0]?.id ?? '';
    if (!model) return;
    localAutoUsed.current = true;
    void connectLocal(first, model);
  }, [step, localLoading, providers, localDetections, localModels, connectLocal]);

  const handleProviderContinue = () => {
    void setupStepSet(SETUP_STEPS.provider, 'done').catch(() => {});
    setStep('crew');
  };
  const handleProviderSkip = () => {
    void setupStepSet(SETUP_STEPS.provider, 'skipped').catch(() => {});
    setStep('crew');
  };

  // ── Crew step ───────────────────────────────────────────────────────────
  const projects = useHaruStore((s) => s.projects);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const defaultDir = useMemo(() => {
    if (lastProjectPath && projects.some((project) => project.path === lastProjectPath)) {
      return lastProjectPath;
    }
    return (
      [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at)[0]?.path ?? ''
    );
  }, [lastProjectPath, projects]);
  const [crewName, setCrewName] = useState('Crew');
  const [crewRoleId, setCrewRoleId] = useState<string>('orchestrator');
  const [crewPersona, setCrewPersona] = useState(
    'Your default crew lead. Handles other crew members or talks with you directly.',
  );
  const [crewAvatar, setCrewAvatar] = useState(crewPurpleAvatars[0].id);
  const [defaultWorkspacePath, setDefaultWorkspacePath] = useState('');
  const [crewDir, setCrewDir] = useState('');
  const [crewBusy, setCrewBusy] = useState(false);
  const [crewError, setCrewError] = useState<string | null>(null);
  const usableProvider = usableProviderRow(providers);
  const providerModelLabel = usableProvider
    ? `${firstRunProviderLabel(usableProvider)}${usableProvider.model ? ` · ${usableProvider.model}` : ''}`
    : 'Not connected yet';

  useEffect(() => {
    let alive = true;
    void resolveDefaultWorkspaceDir()
      .then((path) => {
        if (!alive) return;
        setDefaultWorkspacePath(path);
        setCrewDir((current) => current || path);
      })
      .catch(() => {
        if (alive) setCrewDir((current) => current || '.');
      });
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (crewDir) return;
    if (defaultWorkspacePath) setCrewDir(defaultWorkspacePath);
    else if (defaultDir) setCrewDir(defaultDir);
  }, [defaultWorkspacePath, defaultDir, crewDir]);

  const chooseRole = (preset: (typeof CREW_ROLE_PRESETS)[number]) => {
    setCrewRoleId(preset.id);
    setCrewPersona(preset.persona);
  };

  const saveCrewAndContinue = async () => {
    if (crewBusy || !crewName.trim()) return;
    setCrewBusy(true);
    setCrewError(null);
    const provider = usableProvider?.provider ?? null;
    const model = usableProvider?.model ?? null;
    const dir = crewDir.trim() || defaultWorkspacePath || defaultDir || '.';
    try {
      const list = await botList();
      const existing =
        (Array.isArray(list) ? list : []).find(
          (bot) => bot.name.trim().toLowerCase() === 'crew' || bot.kind === 'general',
        ) ?? null;
      if (existing) {
        await botUpdate(existing.id, {
          name: crewName.trim(),
          persona: crewPersona.trim(),
          dir,
          provider,
          model,
          avatar: crewAvatar,
        });
      } else {
        await botCreate({
          name: crewName.trim(),
          persona: crewPersona.trim(),
          kind: 'general',
          provider,
          model,
          dir,
          max_turns: null,
          avatar: crewAvatar,
          memory_enabled: true,
          memory_notes: '',
          permission_level: 'edits',
          allowed_tools: [],
          denied_tools: [],
        });
      }
      window.dispatchEvent(new Event('haru:bots-changed'));
      void setupStepSet(SETUP_STEPS.crew, 'done').catch(() => {});
      setStep('ready');
    } catch (cause) {
      setCrewError(errorText(cause, 'Could not save your first Crew member.'));
    } finally {
      setCrewBusy(false);
    }
  };

  const finishOnboarding = () => {
    if (hasUsableProvider(providers)) onContinue();
    else onSkip();
  };

  const advanceTheme = () => {
    void setupStepSet(SETUP_STEPS.appearance, 'done').catch(() => {});
    setStep('model');
  };

  return (
    <section className="frp-screen frp-wizard-screen" aria-labelledby="frp-wizard-title">
      <motion.div
        className="frp-wizard"
        initial={reduceMotion ? false : { opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.24, ease: EASE }}
      >
        <header className="frp-wizard-top">
          <div className="frp-wizard-brand">
            <span className="frp-wizard-mark" aria-hidden="true" />
            <span>Aleph setup</span>
          </div>
          <ol className="frp-steps" aria-label="Setup steps">
            {STEPS.map((entry, index) => (
              <li
                key={entry.id}
                className={`frp-step${entry.id === step ? ' is-current' : ''}${
                  index < stepIndex ? ' is-done' : ''
                }`}
                aria-current={entry.id === step ? 'step' : undefined}
              >
                <span className="frp-step-index">
                  {index < stepIndex ? (
                    <PhosphorIcon icon={Check01Icon} size={11} strokeWidth={2.2} color="currentColor" />
                  ) : (
                    index + 1
                  )}
                </span>
                <span className="frp-step-label">{entry.label}</span>
              </li>
            ))}
          </ol>
        </header>

        <motion.div
          key={step}
          className="frp-wizard-body"
          initial={reduceMotion ? false : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.2, ease: EASE }}
        >
          {step === 'theme' && (
            <>
              <div className="frp-step-head">
                <span className="frp-step-eyebrow">Step 1 of 4</span>
                <h1 id="frp-wizard-title" className="frp-title">
                  Make Aleph yours
                </h1>
                <p className="frp-subtitle">
                  Pick a mode and a theme. Everything applies immediately, and you can change it
                  later in Settings → Appearance.
                </p>
              </div>
              <div className="frp-mode-row" role="group" aria-label="Appearance mode">
                {(['dark', 'light', 'system'] as const).map((mode) => (
                  <button
                    key={mode}
                    type="button"
                    className="frp-mode-btn"
                    aria-pressed={themeMode === mode}
                    onClick={() => setThemeMode(mode)}
                  >
                    {mode === 'dark' ? 'Dark' : mode === 'light' ? 'Light' : 'Match system'}
                  </button>
                ))}
              </div>
              <div className="frp-theme-grid" role="radiogroup" aria-label="Theme">
                {visibleThemes.map((entry) => {
                  const active = selectedThemeId === entry.id;
                  return (
                    <button
                      key={entry.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className="frp-theme-card"
                      data-active={active || undefined}
                      onClick={() => chooseTheme(entry.id)}
                    >
                      <span className="frp-theme-swatches" aria-hidden="true">
                        {entry.c.map((color, index) => (
                          <span key={index} style={{ backgroundColor: color }} />
                        ))}
                      </span>
                      <span className="frp-theme-name">{entry.label}</span>
                      <span className="frp-theme-mode">{entry.mode}</span>
                    </button>
                  );
                })}
              </div>
              <div className="frp-wizard-actions">
                <button type="button" className="frp-btn primary" onClick={advanceTheme}>
                  Continue
                </button>
              </div>
            </>
          )}

          {step === 'model' && (
            <>
              <div className="frp-step-head">
                <span className="frp-step-eyebrow">Step 2 of 4</span>
                <h1 id="frp-wizard-title" className="frp-title">
                  Connect a model
                </h1>
                <p className="frp-subtitle">
                  Local models on this computer are detected automatically. You can also connect
                  a cloud provider — one is enough.
                </p>
              </div>
              <section className="frp-local" aria-label="Local models">
                <div className="frp-local-head">
                  <div>
                    <h2 className="frp-local-title">Local models on this computer</h2>
                    <p className="frp-local-sub">
                      Checks Ollama, LM Studio and llama.cpp on loopback automatically.
                    </p>
                  </div>
                  <button
                    type="button"
                    className="frp-link"
                    disabled={localLoading}
                    onClick={() => void scanLocal()}
                  >
                    <PhosphorIcon icon={RefreshIcon} size={11} strokeWidth={1.8} color="currentColor" />
                    {localLoading ? 'Scanning…' : 'Scan again'}
                  </button>
                </div>
                {localNotice && (
                  <p className="frp-local-note" role="status">
                    {localNotice}
                  </p>
                )}
                {localError && (
                  <p className="frp-local-error" role="alert">
                    {localError}
                  </p>
                )}
                {localLoading && localDetections.length === 0 ? (
                  <p className="frp-quiet">Scanning local model servers…</p>
                ) : localDetections.length === 0 ? (
                  <p className="frp-quiet">
                    No local model server detected. Start Ollama, LM Studio or llama.cpp and scan
                    again.
                  </p>
                ) : (
                  <div className="frp-local-rows">
                    {localDetections.map((detection) => {
                      const selectedModel =
                        localModels[detection.provider] ?? detection.models[0]?.id ?? '';
                      return (
                        <div key={detection.provider} className="frp-local-row">
                          <span className="frp-found-mark" aria-hidden="true">
                            <ProviderMark provider={detection.provider} size={16} />
                          </span>
                          <span className="frp-local-copy">
                            <strong>{detection.label}</strong>
                            <span className="frp-local-path">
                              {detection.base_url} · {detection.models.length} model
                              {detection.models.length === 1 ? '' : 's'}
                            </span>
                          </span>
                          <select
                            className="frp-local-select"
                            aria-label={`Model for ${detection.label}`}
                            value={selectedModel}
                            onChange={(event) =>
                              setLocalModels((previous) => ({
                                ...previous,
                                [detection.provider]: event.target.value,
                              }))
                            }
                          >
                            {detection.models.map((model) => (
                              <option key={model.id} value={model.id}>
                                {model.name || model.id}
                              </option>
                            ))}
                          </select>
                          <button
                            type="button"
                            className="frp-btn primary frp-local-use"
                            disabled={localBusy !== null || !selectedModel}
                            onClick={() => void connectLocal(detection, selectedModel)}
                          >
                            {localBusy === detection.provider ? 'Using…' : 'Use'}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
              <FirstRunProviderSetup
                embedded
                providers={providers}
                loading={loading}
                loadFailed={loadFailed}
                onConnected={onConnected}
                onSkip={handleProviderSkip}
                onContinue={handleProviderContinue}
                onRetry={onRetry}
                onOpenSettings={onOpenSettings}
                onBack={() => setStep('theme')}
              />
            </>
          )}

          {step === 'crew' && (
            <>
              <div className="frp-step-head">
                <span className="frp-step-eyebrow">Step 3 of 4</span>
                <h1 id="frp-wizard-title" className="frp-title">
                  Set up your first Crew
                </h1>
                <p className="frp-subtitle">
                  Crew is your orchestrator: it runs work, delegates to other crew members and
                  talks with you directly.
                </p>
              </div>
              <div className="frp-crew-card">
                <div className="frp-crew-avatar">
                  <BotAvatar id="onboarding-crew" avatar={crewAvatar} size={72} />
                  <span className="frp-crew-avatar-caption">Icon</span>
                  <div className="frp-avatar-grid" role="radiogroup" aria-label="Crew icon">
                    {crewPurpleAvatars.map((option) => {
                      const active = crewAvatar === option.id;
                      return (
                        <button
                          key={option.id}
                          type="button"
                          role="radio"
                          aria-checked={active}
                          aria-label={`Use ${option.label} icon`}
                          title={`${option.label} avatar`}
                          className="frp-avatar-choice"
                          data-active={active || undefined}
                          onClick={() => setCrewAvatar(option.id)}
                        >
                          <img src={avatarImageSrc(option.id)} width={42} height={42} alt="" />
                        </button>
                      );
                    })}
                  </div>
                </div>
                <div className="frp-crew-fields">
                  <label className="frp-field">
                    <span>Crew name</span>
                    <input
                      className="frp-input"
                      aria-label="Crew name"
                      value={crewName}
                      onChange={(event) => setCrewName(event.target.value)}
                      placeholder="Crew"
                    />
                  </label>
                  <div className="frp-field">
                    <span>Role</span>
                    <div className="frp-role-grid" role="radiogroup" aria-label="Crew role preset">
                      {CREW_ROLE_PRESETS.map((preset) => (
                        <button
                          key={preset.id}
                          type="button"
                          role="radio"
                          aria-checked={crewRoleId === preset.id}
                          aria-label={`${preset.label} role`}
                          className="frp-role-card"
                          data-active={crewRoleId === preset.id || undefined}
                          onClick={() => chooseRole(preset)}
                        >
                          <strong>{preset.label}</strong>
                          <span>{preset.summary}</span>
                        </button>
                      ))}
                    </div>
                  </div>
                  <label className="frp-field">
                    <span>Role instructions</span>
                    <textarea
                      className="frp-input frp-textarea"
                      aria-label="Crew role"
                      rows={3}
                      value={crewPersona}
                      onChange={(event) => {
                        setCrewRoleId('custom');
                        setCrewPersona(event.target.value);
                      }}
                    />
                  </label>
                  <div className="frp-crew-row">
                    <label className="frp-field">
                      <span>Workspace</span>
                      <select
                        className="frp-input"
                        aria-label="Crew project"
                        value={crewDir}
                        onChange={(event) => setCrewDir(event.target.value)}
                      >
                        <option value={defaultWorkspacePath || '.'}>
                          default - stored in Aleph, not tied to a repo
                        </option>
                        {projects
                          .filter((project) => project.path !== (defaultWorkspacePath || '.'))
                          .map((project) => (
                            <option key={project.id} value={project.path}>
                              {project.name}
                            </option>
                          ))}
                      </select>
                    </label>
                    <div className="frp-field">
                      <span>Model</span>
                      <span className="frp-summary-value">{providerModelLabel}</span>
                    </div>
                  </div>
                </div>
              </div>
              {crewError && (
                <p className="frp-local-error" role="alert">
                  {crewError}
                </p>
              )}
              <div className="frp-wizard-actions">
                <button
                  type="button"
                  className="frp-btn ghost"
                  onClick={() => setStep('model')}
                  disabled={crewBusy}
                >
                  <PhosphorIcon icon={ArrowLeft01Icon} size={12} strokeWidth={1.8} color="currentColor" />
                  Back
                </button>
                <span className="frp-actions-spacer" />
                <button
                  type="button"
                  className="frp-btn ghost"
                  onClick={() => setStep('ready')}
                  disabled={crewBusy}
                >
                  Skip for now
                </button>
                <button
                  type="button"
                  className="frp-btn primary"
                  disabled={crewBusy || !crewName.trim()}
                  onClick={() => void saveCrewAndContinue()}
                >
                  {crewBusy ? 'Saving…' : 'Create crew & continue'}
                </button>
              </div>
            </>
          )}

          {step === 'ready' && (
            <>
              <div className="frp-step-head">
                <span className="frp-step-eyebrow">Step 4 of 4</span>
                <h1 id="frp-wizard-title" className="frp-title">
                  You're ready
                </h1>
                <p className="frp-subtitle">
                  Review your setup, then start using Aleph. Everything here can be changed later
                  in Settings.
                </p>
              </div>
              <dl className="frp-ready-summary">
                <div>
                  <dt>Theme</dt>
                  <dd>
                    {activeThemeEntry?.label ?? activeThemeId} · {themeMode}
                  </dd>
                </div>
                <div>
                  <dt>Model</dt>
                  <dd>
                    {usableProvider
                      ? `${firstRunProviderLabel(usableProvider)}${usableProvider.model ? ` · ${usableProvider.model}` : ''}`
                      : 'No provider connected yet'}
                  </dd>
                </div>
                <div>
                  <dt>Crew</dt>
                  <dd>{crewName.trim() || 'Crew'}</dd>
                </div>
                <div>
                  <dt>Workspace</dt>
                  <dd>{crewDir || defaultDir || 'Home folder'}</dd>
                </div>
              </dl>
              {onSharingChange && (
                <label className="frp-sharing frp-sharing-ready">
                  <input
                    type="checkbox"
                    checked={sharing}
                    onChange={(event) => onSharingChange(event.target.checked)}
                  />
                  <span>
                    <strong>Share lessons across my projects</strong>
                    <small>
                      Optional. Outcomes stay in the local database, and source episodes are never
                      shared. You can turn this off later.
                    </small>
                  </span>
                </label>
              )}
              <div className="frp-wizard-actions">
                <button
                  type="button"
                  className="frp-btn ghost"
                  onClick={() => setStep('crew')}
                >
                  <PhosphorIcon icon={ArrowLeft01Icon} size={12} strokeWidth={1.8} color="currentColor" />
                  Back
                </button>
                <span className="frp-actions-spacer" />
                <button
                  type="button"
                  className="frp-btn ghost"
                  onClick={onSkip}
                >
                  Skip setup
                </button>
                <button
                  type="button"
                  className="frp-btn primary"
                  onClick={finishOnboarding}
                >
                  Finish setup
                </button>
              </div>
            </>
          )}
        </motion.div>
      </motion.div>
    </section>
  );
}
