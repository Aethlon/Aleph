import { useState, useEffect, useRef } from 'react';
import { motion, AnimatePresence, type Variants } from 'framer-motion';
import { useStore } from '../store';
import { invoke } from '../lib/transport';
import { providerSet } from '../lib/api/providers';
import { THEMES } from '../lib/theme/themes';
import { useHaruStore, type Project } from '../store/haruStore';
import { PhosphorIcon } from './PhosphorIcon';
import {
  SETUP_STEPS,
  setupComplete,
  setupIsComplete,
  setupStateGet,
  setupStepSet,
} from '../lib/setupState';
import {
  FolderOpenIcon,
  ArrowRightIcon as ArrowRight01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  MoonIcon as Moon01Icon,
  SunIcon as Sun01Icon,
  CheckIcon as Tick01Icon,
  NotePencilIcon as NoteEditIcon,
  CodeIcon,
  TestTubeIcon,
  ShieldCheckIcon as SecurityCheckIcon,
} from '@phosphor-icons/react';

/* --- Provider data (mirrors SettingsOverlay) --- */

const PROVIDERS = [
  { id: 'deepseek', label: 'DeepSeek', desc: 'Fast & affordable (V3 & R1)', color: '#3b82f6', defaultBase: 'https://api.deepseek.com/chat/completions', defaultModel: 'deepseek-chat' },
  { id: 'opencode', label: 'OpenCode Go/Zen', desc: 'Use your OpenCode plan API key (opencode.ai/auth)', color: '#22d3ee', defaultBase: 'https://api.opencode.ai/chat/completions', defaultModel: 'gpt-5.1-codex-mini' },
  { id: 'openai', label: 'OpenAI', desc: 'GPT-4o & friends', color: '#10b981', defaultBase: 'https://api.openai.com/v1/chat/completions', defaultModel: 'gpt-4o' },
  { id: 'anthropic', label: 'Anthropic', desc: 'Claude series', color: '#d97706', defaultBase: 'https://api.anthropic.com/v1/messages', defaultModel: 'claude-3-5-sonnet-latest' },
  { id: 'gemini', label: 'Google Gemini', desc: 'Gemini models', color: '#8b5cf6', defaultBase: 'https://generativelanguage.googleapis.com/v1beta/models', defaultModel: 'gemini-1.5-flash' },
  { id: 'custom', label: 'Custom', desc: 'OpenAI-compatible', color: '#71717a', defaultBase: '', defaultModel: '' },
];

const FONT_PRESETS = [
  { label: 'Compact', size: 16 },
  { label: 'Default', size: 18 },
  { label: 'Comfortable', size: 20 },
];

const FONTS = {
  sans: "'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
  mono: "'JetBrains Mono', ui-monospace, monospace",
  dotmatrix: "'DotGothic16', monospace",
};

/* ─── Animation variants ─── */

const pageVariants = {
  enter: (dir: number) => ({ opacity: 0, x: dir > 0 ? 40 : -40, scale: 0.98 }),
  center: { opacity: 1, x: 0, scale: 1 },
  exit: (dir: number) => ({ opacity: 0, x: dir > 0 ? -40 : 40, scale: 0.98 }),
};

const fadeUp: Variants = {
  hidden: { opacity: 0, y: 12 },
  visible: (i: number) => ({
    opacity: 1, y: 0,
    transition: { duration: 0.24, delay: i * 0.06, ease: [0.16, 1, 0.3, 1] },
  }),
};

/* ─── Main Component ─── */

const SUB_AGENT_STORAGE_KEY = 'haru-sub-agent-models';

const SUB_AGENT_ROLES = [
  { key: 'planner', label: 'Planner Agent', desc: 'Architectural planning & task breakdown', Icon: NoteEditIcon },
  { key: 'coder', label: 'Coder Agent', desc: 'Code generation & search-and-replace patches', Icon: CodeIcon },
  { key: 'verifier', label: 'Verifier Agent', desc: 'Test runner & diagnostic analysis', Icon: TestTubeIcon },
  { key: 'reviewer', label: 'Reviewer Agent', desc: 'Pre-commit security & code review', Icon: SecurityCheckIcon },
];


function loadSubAgentModels(): Record<string, string> {
  try {
    const raw = localStorage.getItem(SUB_AGENT_STORAGE_KEY);
    return raw ? JSON.parse(raw) : {};
  } catch { return {}; }
}

function saveSubAgentModels(models: Record<string, string>) {
  localStorage.setItem(SUB_AGENT_STORAGE_KEY, JSON.stringify(models));
}

function suggestModelForProvider(provider: string): string {
  const suggestions: Record<string, string> = {
    deepseek: 'deepseek-chat',
    openai: 'gpt-4o',
    anthropic: 'claude-3-5-sonnet-latest',
    gemini: 'gemini-1.5-flash',
  };
  return suggestions[provider] || '';
}

export default function OnboardingOverlay({ onComplete }: { onComplete: () => void }) {
  const [step, setStep] = useState(0); // 0=welcome, 1=appearance, 2=workspace, 3=provider, 4=sub-agents, 5=done
  const [dir, setDir] = useState(1);

  const theme = useStore((s) => s.theme);
  const setTheme = useStore((s) => s.setTheme);
  const appFontSize = useStore((s) => s.appFontSize);
  const setAppFontSize = useStore((s) => s.setAppFontSize);
  const profile = useStore((s) => s.profile);
  const setProfile = useStore((s) => s.setProfile);

  const projects = useHaruStore((s) => s.projects);
  const loadProjects = useHaruStore((s) => s.loadProjects);
  const addProject = useHaruStore((s) => s.addProject);
  const selectProject = useHaruStore((s) => s.selectProject);

  // -- Workspace setup state --
  const [pickedPath, setPickedPath] = useState<string | null>(null);
  const [pickedHasGit, setPickedHasGit] = useState(false);
  const [initGit, setInitGit] = useState(false);
  const [trustAcked, setTrustAcked] = useState(false);
  const [workspaceBusy, setWorkspaceBusy] = useState(false);
  const [chosenProject, setChosenProject] = useState<Project | null>(null);

  // One setup flow owns the product. If the agent window already completed or
  // started setup, this overlay must not ask the same questions again.
  const setupChecked = useRef(false);
  useEffect(() => {
    if (setupChecked.current) return;
    setupChecked.current = true;
    let cancelled = false;
    void setupStateGet()
      .then((state) => {
        if (cancelled || !state) return;
        if (setupIsComplete(state)) {
          setProfile({ hasOnboarded: true });
          onComplete();
        } else if (Object.keys(state.steps ?? {}).length > 0) {
          onComplete();
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [onComplete, setProfile]);

  useEffect(() => {
    if (step === 2) void loadProjects();
  }, [step, loadProjects]);

  const [modeFilter, setModeFilter] = useState<'dark' | 'light'>(
    THEMES.find(t => t.id === theme)?.mode === 'light' ? 'light' : 'dark'
  );
  const filteredThemes = THEMES.filter(t => t.mode === modeFilter);

  const [provider, setProvider] = useState(profile?.aiEditApiProvider || 'deepseek');
  const [apiKey, setApiKey] = useState(profile?.aiEditApiKey || '');
  const [baseUrl, setBaseUrl] = useState('');
  const [model, setModel] = useState('');

  const savedModels = loadSubAgentModels();
  const defaultModel = suggestModelForProvider(provider) || model || 'deepseek-chat';
  const [agentModels, setAgentModels] = useState<Record<string, string>>(() => {
    const base: Record<string, string> = {};
    for (const role of SUB_AGENT_ROLES) {
      base[role.key] = savedModels[role.key] || defaultModel;
    }
    return base;
  });

  const goNext = () => { setDir(1); setStep(s => s + 1); };
  const goBack = () => { setDir(-1); setStep(s => s - 1); };

  const gitProbePath = (p: string) => `${p.replace(/[\\/]+$/, '')}\\.git`;

  const handlePickFolder = async () => {
    try {
      const selected = await import('@tauri-apps/plugin-dialog').then(({ open }) =>
        open({
          directory: true,
          multiple: false,
          title: 'Select a project directory',
        })
      );
      if (!selected) return;
      const path = selected as string;
      setWorkspaceBusy(true);
        // sandboxRoot is required: fs_ops::scoped() logs and runs UNSCOPED
        // without it. The probe path is the folder the user just picked, so
        // scope it to that folder's parent (the project root is not chosen yet).
        const hasGit = await invoke<boolean>('fs_exists', {
          path: gitProbePath(path),
          sandboxRoot: path,
        }).catch(() => false);
      setPickedPath(path);
      setPickedHasGit(!!hasGit);
      setInitGit(false);
    } catch {
      // dialog cancelled or probe failed - leave state untouched
    } finally {
      setWorkspaceBusy(false);
    }
  };

  const handleContinueWorkspace = async () => {
    if (!pickedPath) {
      goNext();
      return;
    }
    if (!trustAcked || workspaceBusy) return;
    setWorkspaceBusy(true);
    try {
      const existing = projects.find((p) => p.path === pickedPath);
      const project = existing ?? (await addProject(pickedPath, true));
      setChosenProject(project);
      goNext();
    } catch {
      goNext();
    } finally {
      setWorkspaceBusy(false);
    }
  };

  const handleSelectRecent = (project: Project) => {
    setChosenProject(project);
    goNext();
  };

  const handleComplete = async () => {
    if (apiKey) {
      setProfile({ aiEditApiKey: apiKey, aiEditApiProvider: provider });
      /* Write the credential to the backend's encrypted store as well as the
         in-memory profile. It used to only do the latter, plus two
         `set_config` calls for the base URL and model - so a key entered during
         onboarding was invisible to the agent harness, which reads the
         encrypted store. The user's first-run key simply did not work until
         they went and re-entered it in Settings -> Providers. */
      await providerSet(provider, apiKey, baseUrl || undefined, model || undefined)
        .catch(() => { /* surfaced in Settings; onboarding must still complete */ });
      if (baseUrl) await invoke('set_config', { key: 'custom_base_url', value: baseUrl }).catch(() => {});
      if (model) await invoke('set_config', { key: 'custom_model', value: model }).catch(() => {});
    }
    saveSubAgentModels(agentModels);
    // Record what this surface settled, then finish the shared setup.
    void setupStepSet(
      SETUP_STEPS.workspace,
      chosenProject ? 'done' : 'skipped',
    ).catch(() => {});
    void setupStepSet(SETUP_STEPS.appearance, 'done').catch(() => {});
    void setupStepSet(SETUP_STEPS.subAgents, 'done').catch(() => {});
    if (apiKey) void setupStepSet(SETUP_STEPS.provider, 'done').catch(() => {});
    void setupComplete().catch(() => {});
    setProfile({ hasOnboarded: true });
    if (chosenProject) {
      await selectProject(chosenProject).catch(() => {});
    }
    onComplete();
  };

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.24 }}
      style={{
        position: 'fixed', inset: 0, zIndex: 9999,
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        background: 'var(--bg-deep)',
        fontFamily: FONTS.sans,
      }}
    >
      {/* Subtle background gradient */}
      <div style={{
        position: 'absolute', inset: 0, pointerEvents: 'none',
        background: 'radial-gradient(ellipse at 50% 0%, color-mix(in srgb, var(--accent) 5%, transparent) 0%, transparent 60%)',
      }} />

      <div style={{
        position: 'relative', width: '100%', maxWidth: 520,
        padding: '0 24px',
      }}>
        {/* Step indicator */}
        {step > 0 && step < 5 && (
          <div style={{
            display: 'flex', gap: 6, justifyContent: 'center',
            marginBottom: 32,
          }}>
            {[1, 2, 3, 4].map(s => (
              <div key={s} style={{
                width: step >= s ? 24 : 6, height: 3, borderRadius: 2,
                background: step >= s ? 'var(--accent-2)' : 'var(--overlay-hover)',
                transition: 'width 0.24s cubic-bezier(0.16,1,0.3,1), background 0.24s cubic-bezier(0.16,1,0.3,1)',
              }} />
            ))}
          </div>
        )}

        <AnimatePresence mode="wait" custom={dir}>
          {/* ── Step 0: Welcome ── */}
          {step === 0 && (
            <motion.div
              key="welcome"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
              style={{ textAlign: 'center' }}
            >
              {/* Logo */}
              <motion.div
                initial={{ scale: 0.8, opacity: 0 }}
                animate={{ scale: 1, opacity: 1 }}
                transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
                style={{ marginBottom: 24 }}
              >
                <svg width="48" height="48" viewBox="0 0 48 48" fill="none" aria-hidden="true">
                  <rect width="48" height="48" rx="12" fill="var(--overlay-hover)" stroke="var(--overlay-active)" strokeWidth="1" />
                  <path d="M16 18L24 14L32 18V30L24 34L16 30V18Z" stroke="var(--accent-2)" strokeWidth="1.5" strokeLinejoin="round" fill="none" />
                  <path d="M24 14V34" stroke="var(--accent-2)" strokeWidth="1" opacity="0.4" />
                  <path d="M16 18L32 30" stroke="var(--accent-2)" strokeWidth="0.8" opacity="0.2" />
                  <path d="M32 18L16 30" stroke="var(--accent-2)" strokeWidth="0.8" opacity="0.2" />
                </svg>
              </motion.div>

              <motion.h1
                custom={1} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-4xl)', fontWeight: 200, color: 'var(--text-main)',
                  margin: '0 0 8px', letterSpacing: '-0.03em',
                }}
              >
                Welcome to Haru
              </motion.h1>

              <motion.p
                custom={2} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-sm)', fontWeight: 300, color: 'var(--text-muted)',
                  margin: '0 0 40px', lineHeight: 1.6, maxWidth: 320, marginLeft: 'auto', marginRight: 'auto',
                }}
              >
                Let&apos;s set up your workspace.
                <br />This will only take a moment.
              </motion.p>

              <motion.button
                custom={3} variants={fadeUp} initial="hidden" animate="visible"
                whileHover={{ scale: 1.02 }}
                whileTap={{ scale: 0.98 }}
                onClick={goNext}
                style={{
                  padding: '10px 32px', borderRadius: 'var(--radius-sm)',
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)', fontSize: 'var(--font-sm)', fontFamily: FONTS.sans,
                  fontWeight: 400, cursor: 'pointer', letterSpacing: '0.01em',
                  transition: 'background 0.15s',
                }}
              >
                Get started
              </motion.button>

              <motion.p
                custom={4} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', marginTop: 16,
                  cursor: 'pointer', opacity: 0.5,
                }}
                onClick={handleComplete}
              >
                Skip setup
              </motion.p>
            </motion.div>
          )}

          {/* ── Step 1: Appearance ── */}
          {step === 1 && (
            <motion.div
              key="appearance"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
            >
              <motion.h2
                custom={0} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-xl)', fontWeight: 300, color: 'var(--text-main)',
                  margin: '0 0 4px', letterSpacing: '-0.02em',
                }}
              >
                Appearance
              </motion.h2>
              <motion.p
                custom={1} variants={fadeUp} initial="hidden" animate="visible"
                style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', margin: '0 0 24px', fontWeight: 300 }}
              >
                Choose a look that suits you.
              </motion.p>

              {/* Mode toggle */}
              <motion.div custom={2} variants={fadeUp} initial="hidden" animate="visible"
                role="radiogroup"
                aria-label="Theme mode"
                style={{ display: 'flex', gap: 8, marginBottom: 20 }}
              >
                {(['dark', 'light'] as const).map(m => (
                  <button
                    key={m}
                    role="radio"
                    aria-checked={modeFilter === m}
                    onClick={() => setModeFilter(m)}
                    style={{
                      flex: 1, padding: '8px 0', borderRadius: 6,
                      display: 'flex', alignItems: 'center', justifyContent: 'center', gap: 6,
                      border: '1px solid',
                      borderColor: modeFilter === m ? 'var(--border-strong)' : 'var(--border-subtle)',
                      background: modeFilter === m ? 'var(--overlay-active)' : 'transparent',
                      color: modeFilter === m ? 'var(--text-main)' : 'var(--text-dim)',
                      fontSize: 'var(--font-2xs)', fontFamily: FONTS.sans, fontWeight: 300,
                      cursor: 'pointer', textTransform: 'capitalize', transition: 'background 0.15s, border-color 0.15s',
                    }}
                  >
                    <PhosphorIcon
                      icon={m === 'dark' ? Moon01Icon : Sun01Icon}
                      size={13}
                      strokeWidth={1.5}
                      color="currentColor"
                    />
                    {m}
                  </button>
                ))}
              </motion.div>

              {/* Theme grid */}
              <motion.div custom={3} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  display: 'grid', gridTemplateColumns: 'repeat(4, 1fr)', gap: 8,
                  marginBottom: 24,
                }}
              >
                {filteredThemes.map(t => {
                  const active = theme === t.id;
                  return (
                    <motion.button
                      key={t.id}
                      onClick={() => setTheme(t.id)}
                      whileHover={{ scale: 1.03 }}
                      whileTap={{ scale: 0.97 }}
                      aria-pressed={active}
                      aria-label={`${t.label} theme`}
                      style={{
                        position: 'relative', padding: '10px 6px', borderRadius: 'var(--radius-sm)',
                        border: '1px solid',
                        borderColor: active ? 'var(--border-strong)' : 'var(--border-subtle)',
                        background: active ? 'var(--overlay-active)' : 'transparent',
                        cursor: 'pointer', display: 'flex', flexDirection: 'column',
                        alignItems: 'center', gap: 6, transition: 'background 0.15s, border-color 0.15s',
                      }}
                    >
                      {active && (
                        <div style={{
                          position: 'absolute', top: 4, right: 4,
                          width: 14, height: 14, borderRadius: '50%',
                          background: 'var(--accent-2)',
                          display: 'flex', alignItems: 'center', justifyContent: 'center',
                        }}>
                          <PhosphorIcon icon={Tick01Icon} size={9} strokeWidth={2.5} color="var(--bg-deep)" />
                        </div>
                      )}
                      <div style={{ display: 'flex', gap: 2 }}>
                        {t.c.slice(0, 4).map((c, i) => (
                          <div key={i} style={{ width: 10, height: 10, borderRadius: 2, background: c }} />
                        ))}
                      </div>
                      <span style={{
                        fontSize: 'var(--font-3xs)', color: active ? 'var(--text-main)' : 'var(--text-dim)',
                        fontFamily: FONTS.sans, fontWeight: 300,
                      }}>
                        {t.label}
                      </span>
                    </motion.button>
                  );
                })}
              </motion.div>

              {/* Font size */}
              <motion.div custom={4} variants={fadeUp} initial="hidden" animate="visible">
                <label style={{
                  display: 'block', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, fontWeight: 400,
                  color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em',
                  marginBottom: 8,
                }}>
                  Font Size
                </label>
                <div style={{ display: 'flex', gap: 6, marginBottom: 12 }}>
                  {FONT_PRESETS.map(p => (
                    <button key={p.label} onClick={() => setAppFontSize(p.size)} style={{
                      flex: 1, padding: '7px 0', borderRadius: 6,
                      border: '1px solid',
                      borderColor: appFontSize === p.size ? 'var(--border-strong)' : 'var(--border-subtle)',
                      background: appFontSize === p.size ? 'var(--overlay-active)' : 'transparent',
                      color: appFontSize === p.size ? 'var(--text-main)' : 'var(--text-dim)',
                      fontSize: 'var(--font-3xs)', fontFamily: FONTS.sans, fontWeight: 300,
                      cursor: 'pointer', transition: 'background 0.15s, border-color 0.15s',
                    }}>
                      {p.label} <span style={{ fontFamily: FONTS.dotmatrix, marginLeft: 2 }}>{p.size}</span>
                    </button>
                  ))}
                </div>
                <div style={{
                  padding: '10px 12px', borderRadius: 'var(--radius-sm)',
                  background: 'var(--overlay-hover)',
                  border: '1px solid var(--border-subtle)',
                }}>
                  <p style={{
                    // The scale floor IS the reader's chosen size, so this sample
                    // previews the smallest text the app actually renders.
                    margin: 0, fontSize: 'var(--font-3xs)',
                    fontFamily: FONTS.sans, fontWeight: 300,
                    color: 'var(--text-main)', lineHeight: 1.5,
                  }}>
                    The quick brown fox jumps over the lazy dog.
                  </p>
                </div>
              </motion.div>

              {/* Nav */}
              <motion.div custom={5} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', justifyContent: 'space-between', marginTop: 28 }}
              >
                <button onClick={goBack} style={{
                  padding: '8px 16px', borderRadius: 6, border: 'none',
                  background: 'transparent', color: 'var(--text-dim)',
                  fontSize: 'var(--font-xs)', fontFamily: FONTS.sans, fontWeight: 300,
                  cursor: 'pointer', transition: 'color 0.15s',
                }}>
                  Back
                </button>
                <button onClick={goNext} style={{
                  padding: '8px 24px', borderRadius: 6,
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: FONTS.sans,
                  fontWeight: 400, cursor: 'pointer', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                }}>
                  Continue
                </button>
              </motion.div>
            </motion.div>
          )}

          {/* -- Step 2: Workspace Setup -- */}
          {step === 2 && (
            <motion.div
              key="workspace"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
            >
              <motion.h2
                custom={0} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-xl)', fontWeight: 300, color: 'var(--text-main)',
                  margin: '0 0 4px', letterSpacing: '-0.02em',
                }}
              >
                Workspace Setup
              </motion.h2>
              <motion.p
                custom={1} variants={fadeUp} initial="hidden" animate="visible"
                style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', margin: '0 0 24px', fontWeight: 300 }}
              >
                Pick a folder to work in - or add it later.
              </motion.p>

              {/* Pick folder */}
              <motion.button
                custom={2} variants={fadeUp} initial="hidden" animate="visible"
                whileHover={{ scale: 1.01 }}
                whileTap={{ scale: 0.99 }}
                onClick={handlePickFolder}
                style={{
                  display: 'flex', alignItems: 'center', gap: 12,
                  width: '100%', padding: '12px 14px', borderRadius: 'var(--radius-sm)',
                  border: '1px solid',
                  borderColor: pickedPath ? 'var(--border-strong)' : 'var(--border-subtle)',
                  background: pickedPath ? 'var(--overlay-hover)' : 'transparent',
                  cursor: 'pointer', textAlign: 'left', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                  marginBottom: 12,
                }}
              >
                <div style={{
                  width: 32, height: 32, borderRadius: 'var(--radius-sm)',
                  display: 'flex', alignItems: 'center', justifyContent: 'center',
                  background: 'var(--accent-soft)', border: '1px solid color-mix(in srgb, var(--accent) 22%, transparent)',
                  flexShrink: 0,
                }}>
                  <PhosphorIcon icon={FolderOpenIcon} size={16} strokeWidth={1.5} color="var(--accent-2)" />
                </div>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ fontSize: 'var(--font-xs)', fontWeight: 400, color: 'var(--text-main)', fontFamily: FONTS.sans }}>
                    Choose project folder…
                  </div>
                  <div style={{
                    fontSize: 'var(--font-3xs)', color: pickedPath ? 'var(--text-muted)' : 'var(--text-dim)',
                    fontFamily: FONTS.mono, fontWeight: 300, marginTop: 1,
                    overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  }}>
                    {pickedPath || 'Select a directory on this machine'}
                  </div>
                </div>
              </motion.button>

              {/* Git init option */}
              {pickedPath && !pickedHasGit && (
                <motion.label
                  initial={{ opacity: 0, height: 0 }}
                  animate={{ opacity: 1, height: 'auto' }}
                  transition={{ duration: 0.2 }}
                  style={{
                    display: 'flex', alignItems: 'center', gap: 8,
                    padding: '8px 12px', marginBottom: 12,
                    borderRadius: 'var(--radius-sm)', background: 'var(--overlay-hover)',
                    border: '1px solid var(--border-subtle)',
                    cursor: workspaceBusy ? 'wait' : 'pointer', overflow: 'hidden',
                  }}
                >
                  <input
                    type="checkbox"
                    checked={initGit}
                    onChange={(e) => setInitGit(e.target.checked)}
                    disabled={workspaceBusy}
                    style={{ accentColor: 'var(--accent)' }}
                  />
                  <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontWeight: 300 }}>
                    Initialize a Git repository here
                  </span>
                </motion.label>
              )}

              {/* Recent projects */}
              {projects.length > 0 && (
                <motion.div custom={3} variants={fadeUp} initial="hidden" animate="visible">
                  <label style={{
                    display: 'block', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, fontWeight: 400,
                    color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em',
                    margin: '4px 0 8px',
                  }}>
                    Recent Projects
                  </label>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxHeight: 132, overflowY: 'auto' }}>
                    {[...projects]
                      .sort((a, b) => b.last_opened_at - a.last_opened_at)
                      .slice(0, 5)
                      .map(p => (
                        <button
                          key={p.id}
                          onClick={() => handleSelectRecent(p)}
                          style={{
                            display: 'flex', alignItems: 'center', gap: 10,
                            padding: '8px 12px', borderRadius: 6,
                            border: '1px solid var(--border-subtle)',
                            background: 'transparent',
                            cursor: 'pointer', textAlign: 'left', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                          }}
                        >
                          <span style={{
                            width: 22, height: 22, borderRadius: 6, flexShrink: 0,
                            background: 'var(--accent-soft)',
                            color: 'var(--accent-2)', fontSize: 'var(--font-3xs)', fontWeight: 500,
                            display: 'flex', alignItems: 'center', justifyContent: 'center',
                          }}>
                            {(p.name || '?').charAt(0).toUpperCase()}
                          </span>
                          <div style={{ flex: 1, minWidth: 0 }}>
                            <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-main)', fontWeight: 400 }}>
                              {p.name}
                            </div>
                            <div style={{
                              fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', fontFamily: FONTS.mono,
                              overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                            }}>
                              {p.path}
                            </div>
                          </div>
                          <PhosphorIcon icon={ArrowRight01Icon} size={14} strokeWidth={1.5} color="var(--text-faint)" />
                        </button>
                      ))}
                  </div>
                </motion.div>
              )}

              {/* Trust explainer */}
              {pickedPath && (
                <motion.div
                  initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: 0.2 }}
                  style={{
                    marginTop: 16, padding: '10px 12px', borderRadius: 'var(--radius-sm)',
                    background: 'var(--overlay-hover)',
                    border: '1px solid var(--border-subtle)',
                  }}
                >
                  <p style={{
                    margin: '0 0 8px', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)',
                    lineHeight: 1.55, fontWeight: 300,
                  }}>
                    Aleph will run build commands and language servers inside this folder.
                  </p>
                  <label style={{ display: 'flex', alignItems: 'center', gap: 8, cursor: workspaceBusy ? 'wait' : 'pointer' }}>
                    <input
                      type="checkbox"
                      checked={trustAcked}
                      onChange={(e) => setTrustAcked(e.target.checked)}
                      disabled={workspaceBusy}
                      style={{ accentColor: 'var(--accent)' }}
                    />
                    <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontWeight: 300 }}>I understand</span>
                  </label>
                </motion.div>
              )}

              {/* Nav */}
              <motion.div custom={4} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', justifyContent: 'space-between', marginTop: 28 }}
              >
                <button onClick={goBack} style={{
                  padding: '8px 16px', borderRadius: 6, border: 'none',
                  background: 'transparent', color: 'var(--text-dim)',
                  fontSize: 'var(--font-xs)', fontFamily: FONTS.sans, fontWeight: 300,
                  cursor: 'pointer', transition: 'color 0.15s',
                }}>
                  Back
                </button>
                <button
                  onClick={() => void handleContinueWorkspace()}
                  disabled={!!pickedPath && (!trustAcked || workspaceBusy)}
                  style={{
                    display: 'flex', alignItems: 'center', gap: 6,
                    padding: '8px 24px', borderRadius: 6,
                    border: '1px solid var(--border)',
                    background: !!pickedPath && (!trustAcked || workspaceBusy)
                      ? 'var(--overlay-hover)'
                      : 'var(--overlay-hover)',
                    color: !!pickedPath && (!trustAcked || workspaceBusy)
                      ? 'var(--text-faint)'
                      : 'var(--text-main)',
                    fontSize: 'var(--font-xs)', fontFamily: FONTS.sans,
                    fontWeight: 400, cursor: !!pickedPath && (!trustAcked || workspaceBusy) ? 'not-allowed' : 'pointer',
                    transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                  }}
                >
                  Continue
                  <PhosphorIcon icon={CheckmarkCircle02Icon} size={13} strokeWidth={1.5} color="currentColor" />
                </button>
              </motion.div>
            </motion.div>
          )}

          {/* -- Step 3: AI Provider -- */}
          {step === 3 && (
            <motion.div
              key="provider"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
            >
              <motion.h2
                custom={0} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-xl)', fontWeight: 300, color: 'var(--text-main)',
                  margin: '0 0 4px', letterSpacing: '-0.02em',
                }}
              >
                AI Provider
              </motion.h2>
              <motion.p
                custom={1} variants={fadeUp} initial="hidden" animate="visible"
                style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', margin: '0 0 24px', fontWeight: 300 }}
              >
                Connect your preferred AI provider.
              </motion.p>

              {/* Provider cards */}
              <motion.div custom={2} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 20 }}
              >
                {PROVIDERS.map(p => {
                  const active = provider === p.id;
                  return (
                    <motion.button
                      key={p.id}
                      onClick={() => { setProvider(p.id); setBaseUrl(p.defaultBase); setModel(p.defaultModel); }}
                      whileHover={{ scale: 1.01 }}
                      whileTap={{ scale: 0.99 }}
                      style={{
                        display: 'flex', alignItems: 'center', gap: 12,
                        padding: '10px 14px', borderRadius: 'var(--radius-sm)',
                        border: '1px solid',
                        borderColor: active ? 'var(--border-strong)' : 'var(--border-subtle)',
                        background: active ? 'var(--overlay-hover)' : 'transparent',
                        cursor: 'pointer', textAlign: 'left', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                      }}
                    >
                      <div style={{
                        width: 32, height: 32, borderRadius: 'var(--radius-sm)',
                        display: 'flex', alignItems: 'center', justifyContent: 'center',
                        background: `${p.color}10`, border: `1px solid ${p.color}20`,
                        flexShrink: 0,
                      }}>
                        <div style={{ width: 8, height: 8, borderRadius: '50%', background: p.color }} />
                      </div>
                      <div style={{ flex: 1, minWidth: 0 }}>
                        <div style={{
                          fontSize: 'var(--font-xs)', fontWeight: 400, color: 'var(--text-main)',
                          fontFamily: FONTS.sans,
                        }}>
                          {p.label}
                        </div>
                        <div style={{
                          fontSize: 'var(--font-3xs)', color: 'var(--text-dim)',
                          fontFamily: FONTS.sans, fontWeight: 300,
                        }}>
                          {p.desc}
                        </div>
                      </div>
                      {active && (
                        <PhosphorIcon
                          icon={CheckmarkCircle02Icon}
                          size={16}
                          strokeWidth={1.25}
                          color="var(--accent-2)"
                          style={{ flexShrink: 0 }}
                        />
                      )}
                    </motion.button>
                  );
                })}
              </motion.div>

              {/* API Key input */}
              <motion.div custom={3} variants={fadeUp} initial="hidden" animate="visible">
                <label style={{
                  display: 'block', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, fontWeight: 400,
                  color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em',
                  marginBottom: 6,
                }}>
                  API Key
                </label>
                <input
                  type="password"
                  value={apiKey}
                  onChange={e => setApiKey(e.target.value)}
                  placeholder={provider === 'custom' ? 'sk-...' : `Enter your ${PROVIDERS.find(p => p.id === provider)?.label} API key`}
                  style={{
                    width: '100%', background: 'transparent',
                    border: '1px solid var(--border)',
                    borderRadius: 6, padding: '9px 12px',
                    color: 'var(--text-main)', fontSize: 'var(--font-xs)',
                    fontFamily: FONTS.sans, fontWeight: 300,
                    outline: 'none', boxSizing: 'border-box',
                    transition: 'border-color 0.15s',
                  }}
                  onFocus={e => e.currentTarget.style.borderColor = 'var(--border-strong)'}
                  onBlur={e => e.currentTarget.style.borderColor = 'var(--overlay-hover)'}
                />
              </motion.div>

              {/* Custom provider extras */}
              {provider === 'custom' && (
                <motion.div
                  initial={{ opacity: 0, height: 0 }}
                  animate={{ opacity: 1, height: 'auto' }}
                  transition={{ duration: 0.2 }}
                  style={{ marginTop: 12, display: 'flex', flexDirection: 'column', gap: 12 }}
                >
                  <div>
                    <label style={{
                      display: 'block', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, fontWeight: 400,
                      color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em',
                      marginBottom: 6,
                    }}>
                      Base URL
                    </label>
                    <input
                      value={baseUrl}
                      onChange={e => setBaseUrl(e.target.value)}
                      placeholder="https://..."
                      style={{
                        width: '100%', background: 'transparent',
                        border: '1px solid var(--border)',
                        borderRadius: 6, padding: '9px 12px',
                        color: 'var(--text-main)', fontSize: 'var(--font-xs)',
                        fontFamily: FONTS.sans, fontWeight: 300,
                        outline: 'none', boxSizing: 'border-box',
                        transition: 'border-color 0.15s',
                      }}
                      onFocus={e => e.currentTarget.style.borderColor = 'var(--border-strong)'}
                      onBlur={e => e.currentTarget.style.borderColor = 'var(--overlay-hover)'}
                    />
                  </div>
                  <div>
                    <label style={{
                      display: 'block', fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, fontWeight: 400,
                      color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.08em',
                      marginBottom: 6,
                    }}>
                      Model
                    </label>
                    <input
                      value={model}
                      onChange={e => setModel(e.target.value)}
                      placeholder="model-name"
                      style={{
                        width: '100%', background: 'transparent',
                        border: '1px solid var(--border)',
                        borderRadius: 6, padding: '9px 12px',
                        color: 'var(--text-main)', fontSize: 'var(--font-xs)',
                        fontFamily: FONTS.sans, fontWeight: 300,
                        outline: 'none', boxSizing: 'border-box',
                        transition: 'border-color 0.15s',
                      }}
                      onFocus={e => e.currentTarget.style.borderColor = 'var(--border-strong)'}
                      onBlur={e => e.currentTarget.style.borderColor = 'var(--overlay-hover)'}
                    />
                  </div>
                </motion.div>
              )}

              {/* Nav */}
              <motion.div custom={4} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', justifyContent: 'space-between', marginTop: 28 }}
              >
                <button onClick={goBack} style={{
                  padding: '8px 16px', borderRadius: 6, border: 'none',
                  background: 'transparent', color: 'var(--text-dim)',
                  fontSize: 'var(--font-xs)', fontFamily: FONTS.sans, fontWeight: 300,
                  cursor: 'pointer', transition: 'color 0.15s',
                }}>
                  Back
                </button>
                <button onClick={goNext} style={{
                  padding: '8px 24px', borderRadius: 6,
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: FONTS.sans,
                  fontWeight: 400, cursor: 'pointer', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                }}>
                  Continue
                </button>
              </motion.div>
            </motion.div>
          )}

          {/* -- Step 4: Sub-Agent Configuration -- */}
          {step === 4 && (
            <motion.div
              key="sub-agents"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
            >
              <motion.h2
                custom={0} variants={fadeUp} initial="hidden" animate="visible"
                style={{
                  fontSize: 'var(--font-xl)', fontWeight: 300, color: 'var(--text-main)',
                  margin: '0 0 4px', letterSpacing: '-0.02em',
                }}
              >
                Agent Roles
              </motion.h2>
              <motion.p
                custom={1} variants={fadeUp} initial="hidden" animate="visible"
                style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', margin: '0 0 24px', fontWeight: 300 }}
              >
                Assign models to each sub-agent role.
              </motion.p>

              <motion.div custom={2} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', flexDirection: 'column', gap: 10 }}
              >
                {SUB_AGENT_ROLES.map((role, _i) => (
                  <div key={role.key} style={{
                    display: 'flex', alignItems: 'center', justifyContent: 'space-between',
                    padding: '12px 14px', borderRadius: 'var(--radius-sm)',
                    border: '1px solid var(--border-subtle)',
                    background: 'var(--overlay-hover)',
                  }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                      <PhosphorIcon
                        icon={role.Icon}
                        size={14}
                        strokeWidth={1.5}
                        color="var(--text-muted)"
                        style={{ flexShrink: 0 }}
                      />
                      <div>
                        <div style={{ fontSize: 'var(--font-2xs)', fontWeight: 400, color: 'var(--text-main)' }}>
                          {role.label}
                        </div>
                        <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontWeight: 300, marginTop: 1 }}>
                          {role.desc}
                        </div>
                      </div>
                    </div>
                    <select
                      value={agentModels[role.key] || defaultModel}
                      onChange={e => setAgentModels(prev => ({ ...prev, [role.key]: e.target.value }))}
                      style={{
                        background: 'var(--overlay-hover)',
                        color: 'var(--text-main)', border: '1px solid var(--border)',
                        borderRadius: 6, padding: '6px 10px', fontSize: 'var(--font-2xs)',
                        fontFamily: FONTS.sans, fontWeight: 300,
                        outline: 'none', cursor: 'pointer', minWidth: 160,
                      }}
                    >
                      <option value={defaultModel}>Same as provider ({defaultModel})</option>
                      <option value="deepseek-chat">DeepSeek Chat</option>
                      <option value="gpt-4o">GPT-4o</option>
                      <option value="gpt-4o-mini">GPT-4o Mini</option>
                      <option value="claude-3-5-sonnet-latest">Claude 3.5 Sonnet</option>
                      <option value="claude-3-5-haiku-latest">Claude 3.5 Haiku</option>
                      <option value="gemini-1.5-flash">Gemini 1.5 Flash</option>
                      <option value="gemini-1.5-pro">Gemini 1.5 Pro</option>
                    </select>
                  </div>
                ))}
              </motion.div>

              <motion.p custom={3} variants={fadeUp} initial="hidden" animate="visible"
                style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', marginTop: 16, lineHeight: 1.5, fontWeight: 300 }}
              >
                Each agent handles a specific task. Assign a faster model for coders, a stronger one for planners.
              </motion.p>

              {/* Nav */}
              <motion.div custom={4} variants={fadeUp} initial="hidden" animate="visible"
                style={{ display: 'flex', justifyContent: 'space-between', marginTop: 28 }}
              >
                <button onClick={goBack} style={{
                  padding: '8px 16px', borderRadius: 6, border: 'none',
                  background: 'transparent', color: 'var(--text-dim)',
                  fontSize: 'var(--font-xs)', fontFamily: FONTS.sans, fontWeight: 300,
                  cursor: 'pointer', transition: 'color 0.15s',
                }}>
                  Back
                </button>
                <button onClick={goNext} style={{
                  padding: '8px 24px', borderRadius: 6,
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: FONTS.sans,
                  fontWeight: 400, cursor: 'pointer', transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                }}>
                  Continue
                </button>
              </motion.div>
            </motion.div>
          )}

          {/* -- Step 5: Done -- */}
          {step === 5 && (
            <motion.div
              key="done"
              custom={dir}
              variants={pageVariants}
              initial="enter" animate="center" exit="exit"
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
              style={{ textAlign: 'center' }}
            >
              {/* Animated checkmark */}
              <motion.div
                initial={{ scale: 0, opacity: 0 }}
                animate={{ scale: 1, opacity: 1 }}
                transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1], delay: 0.1 }}
                style={{ marginBottom: 24 }}
              >
                <svg width="56" height="56" viewBox="0 0 56 56" fill="none" aria-hidden="true">
                  <motion.circle
                    cx="28" cy="28" r="26"
                    stroke="var(--accent-2)"
                    strokeWidth="1"
                    fill="none"
                    initial={{ pathLength: 0 }}
                    animate={{ pathLength: 1 }}
                    transition={{ duration: 0.24, delay: 0.2, ease: [0.16, 1, 0.3, 1] }}
                  />
                  <motion.path
                    d="M18 28L24 34L38 22"
                    stroke="var(--accent-2)"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    fill="none"
                    initial={{ pathLength: 0 }}
                    animate={{ pathLength: 1 }}
                    transition={{ duration: 0.24, delay: 0.4, ease: [0.16, 1, 0.3, 1] }}
                  />
                </svg>
              </motion.div>

              <motion.h2
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.24, delay: 0.35, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  fontSize: 'var(--font-3xl)', fontWeight: 200, color: 'var(--text-main)',
                  margin: '0 0 8px', letterSpacing: '-0.03em',
                }}
              >
                You&apos;re all set
              </motion.h2>

              <motion.p
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.24, delay: 0.4, ease: [0.16, 1, 0.3, 1] }}
                style={{
                  fontSize: 'var(--font-xs)', fontWeight: 300, color: 'var(--text-dim)',
                  margin: '0 0 32px', lineHeight: 1.6,
                }}
              >
                Your workspace is ready.
                <br />You can change these anytime in Settings.
              </motion.p>

              <motion.button
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ duration: 0.24, delay: 0.55, ease: [0.16, 1, 0.3, 1] }}
                whileHover={{ scale: 1.02 }}
                whileTap={{ scale: 0.98 }}
                onClick={handleComplete}
                style={{
                  padding: '10px 32px', borderRadius: 'var(--radius-sm)',
                  border: '1px solid var(--border)',
                  background: 'var(--overlay-hover)',
                  color: 'var(--text-main)', fontSize: 'var(--font-sm)', fontFamily: FONTS.sans,
                  fontWeight: 400, cursor: 'pointer', letterSpacing: '0.01em',
                  transition: 'background 0.15s, border-color 0.15s, color 0.15s',
                }}
              >
                Start using Haru
              </motion.button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </motion.div>
  );
}
