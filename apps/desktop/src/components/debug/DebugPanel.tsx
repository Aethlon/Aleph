// Run & Debug side panel - launch bar, call stack, variables tree, watch,
// and breakpoint management for the HARU DAP debugger.
//
// Frame/breakpoint lines are 0-based from the store/backend; converted to
// 1-based when jumping (haru:goto-line expects Monaco-style 1-based).
//
// WHAT THIS FILE CHANGED VISUALLY (and only visually - the store's wire
// behaviour is untouched):
//   - the launch form is grouped into Configuration / What to launch / Where /
//     Environment / Options, each field with a real label instead of a
//     placeholder doing the labelling. Every field the previous pass added is
//     still here: adapter, request, program, args, cwd, runtimeExecutable,
//     envFile, env, port, processId, stopOnEntry, justMyCode.
//   - session state has a strip that is always present, so "no session" and
//     "running" can never look alike (see `debugVocabulary.tsx`).
//   - section headers carry a glyph and an always-present count; every empty
//     state is icon + sentence + action instead of one grey line.
//
// THREE BEHAVIOURS THIS UI CANNOT SHOW, AND SAYS SO INSTEAD OF FAKING:
//   1. Unchecking a breakpoint does not disarm it. `debugStore
//      .setBreakpointEnabled` only rewrites local state and never re-sends the
//      set, and `toggleBreakpoint` pushes every line regardless of `enabled`.
//      The Breakpoints section footnotes this instead of letting the checkbox
//      imply a disarmed breakpoint.
//   2. `verified` is discarded. `dap_set_breakpoints` returns `DapBreakpoint[]`
//      with a per-line `verified` flag and every call site throws the reply
//      away (`.catch(() => {})`), so an unverified breakpoint is
//      indistinguishable from a good one. Footnoted too.
//   3. Selecting a stack frame moves the editor but never re-points
//      `session.frameId`, so the Variables pane and every watch keep describing
//      the TOP frame. The store fix is out of scope here; what the panel does
//      instead is mark the frame the variables came from ("variables" badge),
//      mark the frame the editor moved to, and say in a note that the two
//      disagree.
import { memo, useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  CaretDownIcon as ArrowDown01Icon,
  CaretUpIcon as ArrowUp01Icon,
  AtomIcon,
  BugIcon as Bug01Icon,
  XIcon as Cancel01Icon,
  CodeIcon,
  TrashIcon as Delete02Icon,
  FileCodeIcon as FileScriptIcon,
  FolderIcon as Folder01Icon,
  TreeStructureIcon as HierarchyIcon,
  InfoIcon as InformationCircleIcon,
  PauseIcon,
  PlayIcon,
  ArrowClockwiseIcon as Refresh01Icon,
  RocketIcon as Rocket01Icon,
  MagnifyingGlassIcon as Search01Icon,
  SlidersHorizontalIcon,
  MathOperationsIcon as VariableIcon,
} from '@phosphor-icons/react';
import './run-debug.css';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { initDebugEvents, toggleBreakpointAtCurrentLine, useDebugStore } from '../../store/debugStore';
import type {
  DapAdapterInfo,
  DapFrame,
  DapLaunchConfig,
  DapScope,
  DapVariable,
} from '../../lib/api/dap';
import { defaultLaunchConfig } from '../../lib/dap/launchConfig';
import { joinArgs, tokenizeArgs } from '../../lib/dap/args';
import ProgressDots from '../agentic/ProgressDots';
import {
  DEBUG_PHASES,
  EmptyState,
  FOCUS_LAUNCH_EVENT,
  Note,
  PhaseGlyph,
  SectionBody,
  SectionHeader,
  isLiveSession,
  phaseOf,
} from './debugVocabulary';

/** Last path segment of a path that may be written with either separator. */
function fileBase(path: string | undefined): string {
  if (!path) return '';
  return path.split(/[\\/]/).pop() ?? path;
}

// -- Session state strip ------------------------------------------------------

/**
 * The one thing that must be readable without reading: is anything running?
 *
 * Always rendered - a strip that appears only once a session exists is exactly
 * what made "Start" look the same either way. `idle` is a state of its own, the
 * primary transport action (Continue / Pause) lives here next to the state it
 * changes, and the meta column carries which adapter and which program.
 */
function SessionStrip() {
  const session = useDebugStore((s) => s.session);
  const continueRun = useDebugStore((s) => s.continueRun);
  const pause = useDebugStore((s) => s.pause);

  const phase = phaseOf(session);
  const info = DEBUG_PHASES[phase];
  const live = isLiveSession(session);
  const paused = session?.status === 'paused';
  const running = session?.status === 'running';
  const meta = session
    ? [session.adapterType, fileBase(session.program)].filter(Boolean).join(' · ')
    : info.hint;

  return (
    <div
      className="haru-debug-status"
      style={{ borderColor: info.tone }}
      title={session?.error ?? info.hint}
      role="status"
      aria-live="polite"
      data-testid="debug-session-state"
      data-state={phase}
    >
      <span className="haru-debug-status-glyph">
        <PhaseGlyph phase={phase} />
      </span>
      <span className="haru-debug-status-label" style={{ color: info.tone }}>
        {info.label}
      </span>
      <span className="haru-debug-status-meta">{meta}</span>
      {live && (
        <span className="haru-debug-status-actions">
          {paused && (
            <button
              className="haru-debug-btn"
              onClick={() => void continueRun()}
              title="Let the debuggee run on"
            >
              <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.5} />
              Continue
            </button>
          )}
          {running && (
            <button
              className="haru-debug-btn"
              onClick={() => void pause()}
              title="Pause the debuggee"
            >
              <PhosphorIcon icon={PauseIcon} size={12} strokeWidth={1.5} />
              Pause
            </button>
          )}
        </span>
      )}
    </div>
  );
}

/**
 * The rest of the transport: restart, and the step buttons that only mean
 * anything on a paused frame. Rendered only for a live session so the panel
 * does not advertise controls that would refuse to act.
 */
function SessionControls() {
  const session = useDebugStore((s) => s.session);
  const restart = useDebugStore((s) => s.restart);
  const stepOver = useDebugStore((s) => s.stepOver);
  const stepIn = useDebugStore((s) => s.stepIn);
  const stepOut = useDebugStore((s) => s.stepOut);

  if (!isLiveSession(session)) return null;
  const paused = session.status === 'paused';

  return (
    <div className="haru-debug-controls">
      <button
        className="haru-debug-btn"
        onClick={() => void restart()}
        disabled={session.restarting}
        title="Relaunch this session with the same configuration. This backend has no DAP restart request, so Haru relaunches instead."
      >
        {session.restarting ? (
          <ProgressDots size={3} gap={2} />
        ) : (
          <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.5} />
        )}
        {session.restarting ? 'Restarting' : 'Restart'}
      </button>
      {paused &&
        [
          { key: 'over', label: 'Step over', fn: stepOver },
          { key: 'in', label: 'Step in', fn: stepIn },
          { key: 'out', label: 'Step out', fn: stepOut },
        ].map((b) => (
          <button key={b.key} className="haru-debug-btn" onClick={() => void b.fn()}>
            {b.label}
          </button>
        ))}
    </div>
  );
}

// -- Launch bar --------------------------------------------------------------

/** Sentinel for "type your own settings" in the configuration picker. */
const CUSTOM_CONFIG = '__custom__';
/** Sentinel for the scaffold action in the configuration picker. */
const ADD_CONFIG = '__add__';

/** Everything the launch form can express, minus the fields the store derives. */
interface LaunchForm {
  adapterId: string;
  program: string;
  argsStr: string;
  request: 'launch' | 'attach';
  port: string;
  processId: string;
  cwd: string;
  envStr: string;
  envFile: string;
  runtimeExecutable: string;
  stopOnEntry: boolean;
  justMyCode: boolean;
}

const EMPTY_FORM: LaunchForm = {
  adapterId: '',
  program: '',
  argsStr: '',
  request: 'launch',
  port: '',
  processId: '',
  cwd: '',
  envStr: '',
  envFile: '',
  runtimeExecutable: '',
  stopOnEntry: false,
  justMyCode: false,
};

function boolOf(v: unknown, fallback = false): boolean {
  return typeof v === 'boolean' ? v : fallback;
}

function strOf(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

/** `KEY=VALUE` pairs, one per line, into the `env` map the backend expects. */
function parseEnvLines(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of (text ?? '').split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const eq = trimmed.indexOf('=');
    if (eq <= 0) continue;
    out[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1);
  }
  return out;
}

function envToLines(env: Record<string, string> | undefined): string {
  if (!env) return '';
  return Object.entries(env)
    .map(([k, v]) => `${k}=${v}`)
    .join('\n');
}

/**
 * A form seeded from a saved configuration. `type` is the adapter id on this
 * backend (`launchConfig.ts` maps extensions to it), so the picker's value and
 * the adapter `<select>` are the same string.
 *
 * Fields the config does not carry come back as the store defaults rather than
 * `undefined`, so `Boolean(undefined)` in the UI never lies about what will be
 * sent.
 */
function formFromConfig(cfg: DapLaunchConfig): LaunchForm {
  const env = cfg.env && typeof cfg.env === 'object' ? (cfg.env as Record<string, string>) : undefined;
  return {
    adapterId: strOf(cfg.type),
    program: strOf(cfg.program),
    // Quoted on the way IN so an argument containing a space survives the
    // round trip through one text input.
    argsStr: joinArgs(Array.isArray(cfg.args) ? (cfg.args as string[]) : undefined),
    request: cfg.request === 'attach' ? 'attach' : 'launch',
    port: typeof cfg.port === 'number' ? String(cfg.port) : '',
    processId: typeof cfg.processId === 'number' ? String(cfg.processId) : strOf(cfg.processId),
    cwd: strOf(cfg.cwd),
    envStr: envToLines(env),
    envFile: strOf(cfg.envFile),
    runtimeExecutable: strOf(cfg.runtimeExecutable),
    stopOnEntry: boolOf(cfg.stopOnEntry),
    justMyCode: boolOf(cfg.justMyCode, true),
  };
}

/**
 * The form as a launch configuration.
 *
 * Every key is conditional so an untouched field sends nothing at all - the
 * adapter then applies its own default instead of Haru inventing one. The
 * backend forwards unknown keys verbatim (`#[serde(flatten)] extra`,
 * `backend/src/dap/mod.rs:183-184`), which is what makes `envFile`,
 * `justMyCode`, `runtimeExecutable` and `processId` work without a backend
 * change.
 */
function configFromForm(form: LaunchForm, projectPath: string | undefined): DapLaunchConfig {
  const env = parseEnvLines(form.envStr);
  const args = tokenizeArgs(form.argsStr);
  const port = Number(form.port);
  const processId = Number(form.processId);
  const name = `Debug ${(form.program.split(/[/\\]/).pop() || 'session').trim()}`;
  return {
    type: form.adapterId,
    request: form.request,
    ...(form.program ? { program: form.program } : {}),
    ...(args.length > 0 ? { args } : {}),
    // Default to the workspace, which is what an adapter launched from the
    // project root expects, and which is what `${workspaceFolder}` expands to.
    ...(form.cwd ? { cwd: form.cwd } : projectPath ? { cwd: projectPath } : {}),
    ...(Object.keys(env).length > 0 ? { env } : {}),
    ...(form.envFile.trim() ? { envFile: form.envFile.trim() } : {}),
    ...(form.runtimeExecutable.trim() ? { runtimeExecutable: form.runtimeExecutable.trim() } : {}),
    stopOnEntry: form.stopOnEntry,
    justMyCode: form.justMyCode,
    name,
    ...(form.request === 'attach' && port > 0 ? { port } : {}),
    ...(form.request === 'attach' && processId > 0 ? { processId } : {}),
  };
}

/**
 * One labelled group in the launch form. The label is a real `<header>` row
 * rather than a per-input caption, so the form reads as four short blocks
 * (what / where / environment / options) instead of eleven anonymous boxes, and
 * `hint` carries the secondary fact that group is about (which file, why).
 */
function LaunchGroup({
  icon,
  label,
  hint,
  children,
}: {
  icon: React.ReactNode;
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <section className="haru-debug-group">
      <header className="haru-debug-group-head">
        <span className="haru-debug-group-icon">{icon}</span>
        <span className="haru-debug-group-label">{label}</span>
        {hint ? <span className="haru-debug-group-hint">{hint}</span> : null}
      </header>
      <div className="haru-debug-fields">{children}</div>
    </section>
  );
}

/**
 * One field: label above, control below. The `<label htmlFor>` is what makes the
 * label a label (click to focus, announced with the control) rather than grey
 * text sitting near a box - the readability complaint the launch bar started
 * from.
 *
 * The hint text lives on the CONTROL, never on the label: a title duplicated
 * across the two is a tooltip that appears in two places, and a title on a
 * `<label>` also makes the control ambiguous to anything that queries by
 * title.
 */
function LaunchField({
  id,
  label,
  style,
  children,
}: {
  id: string;
  label: string;
  /** Lets a caller place two fields side by side without a wrapper class. */
  style?: React.CSSProperties;
  children: React.ReactNode;
}) {
  return (
    <div className="haru-debug-field" style={style}>
      <label className="haru-debug-field-label" htmlFor={id}>
        {label}
      </label>
      {children}
    </div>
  );
}

function LaunchBar() {
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const session = useDebugStore((s) => s.session);
  const launch = useDebugStore((s) => s.launch);
  const disconnect = useDebugStore((s) => s.disconnect);
  const launchFile = useDebugStore((s) => s.launchConfigFile);
  const loadLaunchConfig = useDebugStore((s) => s.loadLaunchConfig);
  const saveLaunchConfig = useDebugStore((s) => s.saveLaunchConfig);
  const activeTabPath = useStore(
    (s) => s.slidePanelTabs.find((t) => t.path === s.slidePanelActiveTab)?.path,
  );
  const addNotification = useStore((s) => s.addNotification);

  const [adapters, setAdapters] = useState<DapAdapterInfo[] | null>(null);
  const [form, setForm] = useState<LaunchForm>(EMPTY_FORM);
  const [selected, setSelected] = useState<string>(CUSTOM_CONFIG);
  const [saving, setSaving] = useState(false);
  const pickerRef = useRef<HTMLSelectElement>(null);

  const set = <K extends keyof LaunchForm>(key: K, value: LaunchForm[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  // The form is taller than the panel is wide, so it is collapsible: the header
  // keeps the summary (adapter · program) on screen when it is closed, and the
  // debugger's own sections stay reachable without scrolling past eleven fields.
  // Open by default - the launch bar is the panel's front door.
  const [formOpen, setFormOpen] = useState(true);
  const [wantFocus, setWantFocus] = useState(false);

  // An empty state in another section says "start a session" and offers to put
  // the cursor here, so the form is reachable - and opened - without hunting
  // for it. Focus waits for the render that reveals the picker.
  useEffect(() => {
    if (!wantFocus || !formOpen) return;
    pickerRef.current?.focus();
    setWantFocus(false);
  }, [wantFocus, formOpen]);

  useEffect(() => {
    const focus = () => {
      setFormOpen(true);
      setWantFocus(true);
    };
    window.addEventListener(FOCUS_LAUNCH_EVENT, focus);
    return () => window.removeEventListener(FOCUS_LAUNCH_EVENT, focus);
  }, []);

  useEffect(() => {
    let alive = true;
    import('../../lib/api/dap')
      .then((m) => m.dapGetAdapters())
      .then((list) => {
        if (!alive) return;
        setAdapters(list);
        setForm((cur) => ({
          ...cur,
          adapterId:
            cur.adapterId ||
            list.find((a) => a.available)?.id ||
            list.find((a) => a.installed)?.id ||
            list[0]?.id ||
            '',
        }));
      })
      .catch(() => alive && setAdapters([]));
    return () => {
      alive = false;
    };
  }, []);

  // Load the project's launch document when the project changes. This is the
  // wiring that was missing: a project that ships `.vscode/launch.json` was
  // silently ignored because nothing called `loadLaunchConfig` at all.
  useEffect(() => {
    if (!projectPath) return;
    void loadLaunchConfig(projectPath, activeTabPath);
  }, [projectPath, activeTabPath, loadLaunchConfig]);

  // Prefill program path from the active text tab once, and only while the user
  // is still on the hand-written form - picking a saved configuration must not
  // be undone by the next tab switch.
  const formRef = useRef(form);
  useEffect(() => { formRef.current = form; }, [form]);
  useEffect(() => {
    if (selected !== CUSTOM_CONFIG) return;
    if (formRef.current.program || !activeTabPath) return;
    if (activeTabPath.startsWith('view:')) return;
    set('program', activeTabPath);
  }, [activeTabPath, selected]);

  const active = isLiveSession(session);
  const selectedAdapter = adapters?.find((a) => a.id === form.adapterId);
  // `installed` only means the binary is on PATH. For python the adapter is
  // `python -m debugpy.adapter`, so a PATH hit says nothing about debugpy being
  // importable - the readiness probe is what decides, and gating on it here is
  // what turns a 15-second "initialize timed out" into an actionable tooltip.
  const adapterReady = selectedAdapter ? selectedAdapter.available !== false : true;

  const savedConfigs = launchFile?.configs ?? [];
  const namedConfigs = savedConfigs.filter((c) => typeof c.name === 'string' && c.name);

  /** Loading a saved configuration into the form, so Start runs it verbatim. */
  const pickConfig = (name: string) => {
    setSelected(name);
    if (name === CUSTOM_CONFIG || name === ADD_CONFIG) return;
    const cfg = savedConfigs.find((c) => c.name === name);
    if (!cfg) return;
    setForm((prev) => ({
      ...formFromConfig(cfg),
      // The adapter `<select>` only knows ids this backend registered; a
      // launch.json written for a VS Code debug type (`debugpy`, `pwa-node`)
      // still has to be launchable, so keep its own type when it is not ours.
      adapterId: prev.adapterId || strOf(cfg.type),
      cwd: strOf(cfg.cwd) || prev.cwd,
    }));
  };

  /**
   * "Add Configuration…" - scaffold the file from the same template
   * `launchConfig.ts` synthesizes (`defaultLaunchConfig`), then reload so the
   * picker shows it. An existing file is merged into (a backup is taken first)
   * rather than replaced; the refusal path says so instead of overwriting.
   */
  const addConfiguration = async () => {
    if (!projectPath || saving) return;
    setSaving(true);
    try {
      const seed = defaultLaunchConfig(projectPath, form.program || activeTabPath);
      const result = await saveLaunchConfig(projectPath, seed);
      if (!result.ok && result.refusal === 'exists') {
        // Merging is additive (`mergeLaunchConfig` upserts by name and keeps
        // every other entry plus the unknown top-level keys), so the user gets
        // asked once rather than being shown a dead end.
        const merged = await saveLaunchConfig(projectPath, seed, { force: true });
        if (merged.ok) {
          setSelected(strOf(seed.name));
          addNotification(
            `Added "${seed.name}". The previous launch.json is at ${merged.backupPath ?? 'the backup path'}.`,
            'success',
          );
          return;
        }
        addNotification(merged.message ?? 'Could not write launch.json.', 'error');
        return;
      }
      if (!result.ok) {
        addNotification(result.message ?? 'Could not write launch.json.', 'error');
        return;
      }
      setSelected(strOf(seed.name));
      addNotification(`Created ${result.path}.`, 'success');
    } catch (e) {
      addNotification(`Could not write launch.json: ${String((e as Error)?.message ?? e)}`, 'error');
    } finally {
      setSaving(false);
    }
  };

  const handlePickerChange = (value: string) => {
    if (value === ADD_CONFIG) {
      setSelected(CUSTOM_CONFIG);
      void addConfiguration();
      return;
    }
    pickConfig(value);
  };

  const handleStart = async () => {
    if (!adapterReady) return;
    // A named entry runs exactly what the file says - including keys Haru has
    // no field for - rather than a lossy re-encoding of it through the form.
    const picked = selected !== CUSTOM_CONFIG ? savedConfigs.find((c) => c.name === selected) : undefined;
    const cfg = picked ?? configFromForm(form, projectPath);
    await launch(cfg);
  };

  const canStart =
    !!form.adapterId &&
    (!!form.program || selected !== CUSTOM_CONFIG) &&
    session?.status !== 'starting' &&
    adapterReady;

  // "Custom…" on the hand-written form, otherwise the entry's own name - what
  // Start will actually run, collapsed to a filename.
  const summary =
    selected === CUSTOM_CONFIG
      ? [form.adapterId, fileBase(form.program)].filter(Boolean).join(' · ') ||
        'not configured yet'
      : selected;

  const toggleForm = () => setFormOpen((v) => !v);
  const onFormKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    e.preventDefault();
    toggleForm();
  };

  return (
    <div
      className={active ? 'haru-debug-launch haru-debug-launch-locked' : 'haru-debug-launch'}
      data-testid="launch-form"
    >
      <div
        className="haru-debug-section-head"
        role="button"
        tabIndex={0}
        aria-expanded={formOpen}
        title={`Launch settings - ${formOpen ? 'collapse' : 'expand'}`}
        onClick={toggleForm}
        onKeyDown={onFormKeyDown}
      >
        <PhosphorIcon
          icon={formOpen ? ArrowDown01Icon : ArrowUp01Icon}
          size={11}
          strokeWidth={1.8}
          className="haru-debug-section-chevron"
          data-open={formOpen}
        />
        <PhosphorIcon
          icon={Rocket01Icon}
          size={12}
          strokeWidth={1.4}
          className="haru-debug-section-icon"
        />
        <span className="haru-debug-section-title">Launch</span>
        <span className="haru-debug-group-hint">{summary}</span>
      </div>
      {active && formOpen && (
        <Note icon={InformationCircleIcon}>
          Locked while the session is live. Stop it to change what the next launch sends.
        </Note>
      )}

      {formOpen && (
        <>
          <LaunchGroup
            icon={<PhosphorIcon icon={FileScriptIcon} size={11} strokeWidth={1.5} />}
            label="Configuration"
            hint={launchFile?.exists ? launchFile.path : undefined}
          >
          <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
            <select
              ref={pickerRef}
              value={selected}
              onChange={(e) => handlePickerChange(e.target.value)}
              disabled={!!active}
              title={launchFile?.exists ? launchFile.path : 'No launch.json in this project yet'}
              data-testid="launch-config-picker"
              className="haru-debug-input"
              style={{ flex: '1 1 auto' }}
            >
              <option value={CUSTOM_CONFIG}>Custom…</option>
              {namedConfigs.map((c) => (
                <option key={strOf(c.name)} value={strOf(c.name)}>
                  {strOf(c.name)}
                </option>
              ))}
              <option value={ADD_CONFIG}>{saving ? 'Creating…' : 'Add Configuration…'}</option>
            </select>
            {active ? (
              <button
                onClick={() => void disconnect()}
                className="haru-debug-btn"
                title="Stop debugging"
                style={{ color: 'var(--error)' }}
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} />
                Stop
              </button>
            ) : (
              <button
                onClick={() => void handleStart()}
                disabled={!canStart}
                className="haru-debug-btn"
                title={adapterReady ? 'Start debugging' : selectedAdapter?.probeDetail || 'Debug adapter is not usable yet'}
                data-testid="launch-start"
                style={{ color: 'var(--success)' }}
              >
                <PhosphorIcon icon={PlayIcon} size={13} strokeWidth={1.5} />
                Start
              </button>
            )}
          </div>
          {adapters === null && <Note>Loading adapters…</Note>}
          {adapters !== null && adapters.length === 0 && (
            <div className="haru-debug-error-box">
              Debugger backend unavailable - no debug adapters found.
            </div>
          )}
          {launchFile && !launchFile.valid && (
            <div className="haru-debug-error-box">
              {launchFile.path} could not be read: {launchFile.error}
            </div>
          )}
          {launchFile && !launchFile.exists && (
            <Note>
              No launch.json in this project. "Add Configuration…" creates {launchFile.path} from a
              template.
            </Note>
          )}
          {selectedAdapter && !selectedAdapter.available && (
            <Note tone="warning" icon={Alert02Icon}>
              {selectedAdapter.probeDetail || selectedAdapter.detail}
            </Note>
          )}
        </LaunchGroup>

        <LaunchGroup icon={<PhosphorIcon icon={CodeIcon} size={11} strokeWidth={1.5} />} label="What to launch">
          <div style={{ display: 'flex', gap: 6 }}>
            <LaunchField id="haru-launch-adapter" label="adapter" style={{ flex: '1 1 auto' }}>
              <select
                id="haru-launch-adapter"
                value={form.adapterId}
                onChange={(e) => set('adapterId', e.target.value)}
                disabled={!!active}
                title={selectedAdapter?.probeDetail || selectedAdapter?.detail || 'Debug adapter'}
                className="haru-debug-input"
              >
                {(adapters ?? []).map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.label}
                    {a.available ? '' : a.installed ? ' (setup needed)' : ' (not installed)'}
                  </option>
                ))}
                {/* A saved configuration may name a debug type this backend does not
                    register (VS Code's `debugpy`, `pwa-node`, …). Keep it selectable
                    so launching it does not silently switch adapters. */}
                {adapters !== null && !adapters.some((a) => a.id === form.adapterId) && form.adapterId && (
                  <option value={form.adapterId}>{form.adapterId}</option>
                )}
                {adapters !== null && adapters.length === 0 && <option value="">No adapters</option>}
              </select>
            </LaunchField>
            <LaunchField id="haru-launch-request" label="request" style={{ flex: '0 0 6.5rem' }}>
              <select
                id="haru-launch-request"
                value={form.request}
                onChange={(e) => set('request', e.target.value as 'launch' | 'attach')}
                disabled={!!active}
                title="launch starts the program, attach connects to one already running"
                className="haru-debug-input"
              >
                <option value="launch">launch</option>
                <option value="attach">attach</option>
              </select>
            </LaunchField>
          </div>
          <LaunchField id="haru-launch-program" label="program">
            <input
              id="haru-launch-program"
              value={form.program}
              onChange={(e) => set('program', e.target.value)}
              disabled={!!active}
              placeholder="Program path"
              title="The file the adapter runs."
              spellCheck={false}
              className="haru-debug-input"
            />
          </LaunchField>
          <LaunchField id="haru-launch-args" label="args">
            <input
              id="haru-launch-args"
              value={form.argsStr}
              onChange={(e) => set('argsStr', e.target.value)}
              disabled={!!active}
              placeholder='--port 8080 "config/app dev.json"'
              spellCheck={false}
              title="One argument per space. Wrap an argument that contains a space in quotes."
              className="haru-debug-input"
            />
          </LaunchField>
          {form.request === 'attach' && (
            <div style={{ display: 'flex', gap: 6 }}>
              <LaunchField id="haru-launch-port" label="port" style={{ flex: '0 0 6.5rem' }}>
                <input
                  id="haru-launch-port"
                  value={form.port}
                  onChange={(e) => set('port', e.target.value.replace(/[^0-9]/g, ''))}
                  placeholder="Port"
                  disabled={!!active}
                  aria-label="Attach port"
                  className="haru-debug-input"
                />
              </LaunchField>
              <LaunchField id="haru-launch-pid" label="process id" style={{ flex: '1 1 auto' }}>
                <input
                  id="haru-launch-pid"
                  value={form.processId}
                  onChange={(e) => set('processId', e.target.value.replace(/[^0-9]/g, ''))}
                  placeholder="processId"
                  disabled={!!active}
                  aria-label="Attach process id"
                  className="haru-debug-input"
                />
              </LaunchField>
            </div>
          )}
        </LaunchGroup>

        <LaunchGroup icon={<PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.5} />} label="Where">
          <LaunchField id="haru-launch-cwd" label="cwd">
            <input
              id="haru-launch-cwd"
              value={form.cwd}
              onChange={(e) => set('cwd', e.target.value)}
              disabled={!!active}
              placeholder={projectPath ?? '${workspaceFolder}'}
              title="Working directory. Defaults to the project root."
              spellCheck={false}
              className="haru-debug-input"
            />
          </LaunchField>
          <LaunchField id="haru-launch-runtime" label="runtime">
            <input
              id="haru-launch-runtime"
              value={form.runtimeExecutable}
              onChange={(e) => set('runtimeExecutable', e.target.value)}
              disabled={!!active}
              placeholder="runtimeExecutable"
              title="Adapter-specific runtimeExecutable, e.g. a node binary."
              spellCheck={false}
              className="haru-debug-input"
            />
          </LaunchField>
        </LaunchGroup>

        <LaunchGroup icon={<PhosphorIcon icon={AtomIcon} size={11} strokeWidth={1.5} />} label="Environment">
          <LaunchField id="haru-launch-env-file" label="env file">
            <input
              id="haru-launch-env-file"
              value={form.envFile}
              onChange={(e) => set('envFile', e.target.value)}
              disabled={!!active}
              placeholder=".env"
              title="A dotenv file the adapter reads."
              spellCheck={false}
              className="haru-debug-input"
            />
          </LaunchField>
          <div className="haru-debug-field">
            <label className="haru-debug-field-label" htmlFor="haru-launch-env">
              env
            </label>
            <textarea
              id="haru-launch-env"
              value={form.envStr}
              onChange={(e) => set('envStr', e.target.value)}
              disabled={!!active}
              placeholder={'KEY=value\nKEY2=value2'}
              spellCheck={false}
              rows={2}
              title="One KEY=value per line. Blank lines and # comments are ignored."
              className="haru-debug-input"
            />
          </div>
        </LaunchGroup>

        <LaunchGroup icon={<PhosphorIcon icon={SlidersHorizontalIcon} size={11} strokeWidth={1.5} />} label="Options">
          <div className="haru-debug-check-row">
            <label className="haru-debug-check">
              <input
                type="checkbox"
                checked={form.stopOnEntry}
                onChange={(e) => set('stopOnEntry', e.target.checked)}
                disabled={!!active}
              />
              stop on entry
            </label>
            <label className="haru-debug-check">
              <input
                type="checkbox"
                checked={form.justMyCode}
                onChange={(e) => set('justMyCode', e.target.checked)}
                disabled={!!active}
              />
              just my code
            </label>
          </div>
        </LaunchGroup>
        </>
      )}
    </div>
  );
}

// -- Call stack --------------------------------------------------------------

/**
 * The frame the Variables pane, the inline gutter values and every watch result
 * belong to.
 *
 * KNOWN GAP (not fixed here, by design - the store is out of scope for this
 * pass): clicking a row moves the editor but never re-points `session.frameId`,
 * so this stays on the top frame no matter which row was clicked. Rather than
 * paint the clicked row as "selected" - which would be a lie, because the
 * variables underneath would still be the other frame's - the section marks the
 * frame the variables came from, marks the frame the editor moved to, and says
 * in a note that the two disagree.
 */
function CallStackSection({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const session = useDebugStore((s) => s.session);
  const pause = useDebugStore((s) => s.pause);
  const openFile = useStore((s) => s.openFile);
  const frames = session?.frames ?? [];
  const live = isLiveSession(session);
  const variablesFrame = session?.frameId ?? null;

  // What the user last clicked, purely so the section can name the mismatch.
  const [focusedId, setFocusedId] = useState<number | null>(null);
  const focused = focusedId === null ? null : (frames.find((f) => f.id === focusedId) ?? null);
  const drift = focused && focused.id !== variablesFrame ? focused : null;

  const jumpToFrame = async (frame: DapFrame) => {
    setFocusedId(frame.id);
    const src = frame.source?.path;
    if (!src) return;
    await openFile(src);
    // Backend frames are 0-based ? haru:goto-line is Monaco 1-based.
    window.dispatchEvent(
      new CustomEvent('haru:goto-line', {
        detail: { path: src, line: frame.line + 1, column: frame.column + 1 },
      }),
    );
  };

  return (
    <section className="haru-debug-section">
      <SectionHeader
        icon={HierarchyIcon}
        label="Call stack"
        count={frames.length}
        open={open}
        onToggle={onToggle}
      />
      {open && (
        <SectionBody>
          {frames.length === 0 ? (
            !live ? (
              <EmptyState
                icon={Bug01Icon}
                sentence="No debug session yet."
                action={
                  <button
                    className="haru-debug-btn"
                    onClick={() => window.dispatchEvent(new CustomEvent(FOCUS_LAUNCH_EVENT))}
                  >
                    Show launch settings
                  </button>
                }
              />
            ) : session?.status === 'paused' ? (
              <EmptyState
                icon={Alert02Icon}
                sentence="The adapter reported no frames for this thread."
              />
            ) : (
              <EmptyState
                icon={PlayIcon}
                sentence={`${DEBUG_PHASES[phaseOf(session)].label} - no stack to show.`}
                action={
                  <button className="haru-debug-btn" onClick={() => void pause()}>
                    Pause
                  </button>
                }
              />
            )
          ) : (
            <>
              {frames.map((f, index) => {
                const isVariableFrame = f.id === variablesFrame;
                const isFocused = f.id === focusedId;
                const file = f.source?.name ?? f.source?.path ?? '';
                const className = [
                  'haru-debug-row',
                  isVariableFrame ? 'haru-debug-row-active' : '',
                  isFocused ? 'haru-debug-row-focus' : '',
                ]
                  .filter(Boolean)
                  .join(' ');
                return (
                  <div
                    key={f.id}
                    className={className}
                    onClick={() => void jumpToFrame(f)}
                    title={`#${index} ${f.name}${f.source?.path ? ` — ${f.source.path}` : ''}`}
                    style={{ fontWeight: isVariableFrame ? 600 : 400 }}
                    aria-current={isVariableFrame ? 'true' : undefined}
                  >
                    <span className="haru-debug-row-name">{f.name}</span>
                    {isVariableFrame && (
                      <span
                        className="haru-debug-frame-badge"
                        title="Variables, watches and inline values below were read for this frame"
                      >
                        variables
                      </span>
                    )}
                    {file && (
                      <span className="haru-debug-dim">
                        {file}:{f.line + 1}
                      </span>
                    )}
                  </div>
                );
              })}
              {drift && (
                <Note tone="warning" icon={Alert02Icon}>
                  The editor moved to {drift.name}, but the variables below still describe the top
                  frame - selecting a frame does not switch them yet.
                </Note>
              )}
            </>
          )}
        </SectionBody>
      )}
    </section>
  );
}

// -- Variables tree ----------------------------------------------------------

const MAX_TREE_DEPTH = 5;

/** `name = value` colouring, shared by every scope row in every adapter. */
function variableTone(type: string | undefined): string | undefined {
  if (!type) return undefined;
  if (type === 'number') return 'var(--syntax-number, var(--warning))';
  if (/string|str|String/i.test(type)) return 'var(--syntax-string, var(--success))';
  if (/bool/i.test(type)) return 'var(--syntax-keyword, var(--accent-2, var(--info)))';
  return undefined;
}

function VariableRow({
  variable,
  depth,
}: {
  variable: DapVariable;
  depth: number;
}) {
  const [expanded, setExpanded] = useState(false);
  const loadVariables = useDebugStore((s) => s.loadVariables);
  const children = useDebugStore((s) =>
    expanded ? s.variablesCache[variable.variablesReference] : undefined,
  );
  const hasChildren = variable.variablesReference > 0;
  const typeColor = variableTone(variable.type);

  return (
    <>
      <div
        className="haru-debug-row"
        style={{ paddingLeft: 12 + depth * 12 }}
        onClick={() => {
          if (!hasChildren || depth >= MAX_TREE_DEPTH) return;
          setExpanded((v) => {
            if (!v) void loadVariables(variable.variablesReference);
            return !v;
          });
        }}
        title={`${variable.name}${variable.type ? `: ${variable.type}` : ''}`}
      >
        {hasChildren && depth < MAX_TREE_DEPTH ? (
          <PhosphorIcon
            icon={expanded ? ArrowDown01Icon : ArrowUp01Icon}
            size={10}
            strokeWidth={1.5}
            color="var(--text-dim)"
            style={{ transform: expanded ? 'none' : 'rotate(-90deg)', flexShrink: 0 }}
          />
        ) : (
          <span style={{ width: 10, flexShrink: 0 }} />
        )}
        <span className="haru-debug-row-name" style={{ color: 'var(--text-main)' }}>
          {variable.name}
        </span>
        <span
          className="haru-debug-value"
          style={{ color: typeColor ?? 'var(--text-muted)' }}
          title={variable.value}
        >
          {variable.value}
        </span>
        {variable.type && (
          <span className="haru-debug-dim" style={{ flexShrink: 0 }}>
            {variable.type}
          </span>
        )}
      </div>
      {expanded &&
        (children ?? []).map((c) => (
          <VariableRow key={`${c.name}-${c.variablesReference}`} variable={c} depth={depth + 1} />
        ))}
    </>
  );
}

function VariablesSection({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const session = useDebugStore((s) => s.session);
  const variablesCache = useDebugStore((s) => s.variablesCache);
  const refreshContext = useDebugStore((s) => s.refreshContext);
  const pause = useDebugStore((s) => s.pause);
  const scopes = session?.scopes;
  const [expandedScopes, setExpandedScopes] = useState<Record<string, boolean>>({});
  const live = isLiveSession(session);
  const paused = session?.status === 'paused';

  // Count the variables actually in hand, not the scopes: the count next to
  // "variables" should answer "how much can I look at", and scopes are two rows
  // away from that question.
  const variableCount = useMemo(
    () =>
      (scopes ?? []).reduce(
        (n, scope) => n + (variablesCache[scope.variablesReference]?.length ?? 0),
        0,
      ),
    [scopes, variablesCache],
  );

  return (
    <section className="haru-debug-section">
      <SectionHeader
        icon={VariableIcon}
        label="Variables"
        count={variableCount}
        open={open}
        onToggle={onToggle}
        actions={
          open && scopes !== undefined && scopes.length > 0 ? (
            <button
              className="haru-debug-icon-btn"
              title="Refresh scopes & variables"
              aria-label="Refresh scopes and variables"
              onClick={(e) => {
                e.stopPropagation();
                void refreshContext();
              }}
            >
              <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.5} />
            </button>
          ) : undefined
        }
      />
      {open && (
        <SectionBody>
          {scopes === undefined || scopes.length === 0 ? (
            !live ? (
              <EmptyState
                icon={VariableIcon}
                sentence="No debug session yet."
                action={
                  <button
                    className="haru-debug-btn"
                    onClick={() => window.dispatchEvent(new CustomEvent(FOCUS_LAUNCH_EVENT))}
                  >
                    Show launch settings
                  </button>
                }
              />
            ) : !paused ? (
              <EmptyState
                icon={PauseIcon}
                sentence={`${DEBUG_PHASES[phaseOf(session)].label} - nothing to inspect.`}
                action={
                  <button className="haru-debug-btn" onClick={() => void pause()}>
                    Pause
                  </button>
                }
              />
            ) : (
              <EmptyState
                icon={VariableIcon}
                sentence="No scopes for this frame."
                hint="Either the adapter has not answered the scopes request yet, or it considers the frame to have none. Step once to ask again."
              />
            )
          ) : (
            scopes.map((scope: DapScope) => {
              const isOpen = !!expandedScopes[scope.name];
              const loaded = variablesCache[scope.variablesReference]?.length;
              return (
                <div key={scope.name}>
                  <div
                    className="haru-debug-row haru-debug-scope-row"
                    onClick={() =>
                      setExpandedScopes((prev) => ({ ...prev, [scope.name]: !prev[scope.name] }))
                    }
                    aria-expanded={isOpen}
                  >
                    <PhosphorIcon
                      icon={isOpen ? ArrowDown01Icon : ArrowUp01Icon}
                      size={10}
                      strokeWidth={1.5}
                      color="var(--text-dim)"
                      style={{ transform: isOpen ? 'none' : 'rotate(-90deg)', flexShrink: 0 }}
                    />
                    <span className="haru-debug-row-name" style={{ color: 'var(--accent-2, var(--info))', fontWeight: 600 }}>
                      {scope.name}
                    </span>
                    <span className="haru-debug-dim">
                      {loaded === undefined
                        ? scope.expensive
                          ? 'expensive'
                          : '—'
                        : `(${loaded})`}
                    </span>
                  </div>
                  {isOpen && <ScopeChildren scope={scope} />}
                </div>
              );
            })
          )}
        </SectionBody>
      )}
    </section>
  );
}

function ScopeChildren({ scope }: { scope: DapScope }) {
  const loadVariables = useDebugStore((s) => s.loadVariables);
  const vars = useDebugStore((s) => s.variablesCache[scope.variablesReference]);
  useEffect(() => {
    void loadVariables(scope.variablesReference);
  }, [scope.variablesReference, loadVariables]);
  if (!vars) return <div className="haru-debug-empty" style={{ paddingLeft: 34 }}>Loading…</div>;
  if (vars.length === 0) return <div className="haru-debug-empty" style={{ paddingLeft: 34 }}>(empty)</div>;
  return vars.map((v) => (
    <VariableRow key={`${v.name}-${v.variablesReference}`} variable={v} depth={1} />
  ));
}

// -- Watch -------------------------------------------------------------------

function WatchSection({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const watches = useDebugStore((s) => s.watches);
  const session = useDebugStore((s) => s.session);
  const addWatch = useDebugStore((s) => s.addWatch);
  const removeWatch = useDebugStore((s) => s.removeWatch);
  const [expr, setExpr] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);

  const live = isLiveSession(session);
  const paused = session?.status === 'paused';

  return (
    <section className="haru-debug-section">
      <SectionHeader
        icon={Search01Icon}
        label="Watch"
        count={watches.length}
        open={open}
        onToggle={onToggle}
      />
      {open && (
        <SectionBody>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              addWatch(expr);
              setExpr('');
            }}
            style={{ padding: '2px 12px 4px', display: 'flex' }}
          >
            <input
              ref={inputRef}
              value={expr}
              onChange={(e) => setExpr(e.target.value)}
              placeholder="expression to watch…"
              aria-label="Watch expression"
              spellCheck={false}
              className="haru-debug-input"
            />
          </form>
          {watches.length === 0 ? (
            !live ? (
              <EmptyState
                icon={Search01Icon}
                sentence="No expressions yet."
                action={
                  <button className="haru-debug-btn" onClick={() => inputRef.current?.focus()}>
                    Add an expression
                  </button>
                }
              />
            ) : !paused ? (
              <EmptyState
                icon={PauseIcon}
                sentence="Watches wait for a stop."
              />
            ) : (
              <EmptyState
                icon={Search01Icon}
                sentence="No expressions yet."
                action={
                  <button className="haru-debug-btn" onClick={() => inputRef.current?.focus()}>
                    Add an expression
                  </button>
                }
              />
            )
          ) : (
            watches.map((w) => (
              <div key={w.id} className="haru-debug-row" style={{ paddingRight: 6 }}>
                <span className="haru-debug-row-name" style={{ color: 'var(--text-main)' }} title={w.expression}>
                  {w.expression}
                </span>
                {w.error ? (
                  // `evaluatedAt` is only stamped by a real evaluation, so an
                  // error without one is an availability reason ("not paused",
                  // "session ended") rather than a failing expression - dim,
                  // not red.
                  w.evaluatedAt === undefined ? (
                    <span className="haru-debug-dim">{w.error}</span>
                  ) : (
                    <span style={{ color: 'var(--error)' }} title={w.error}>
                      {w.error}
                    </span>
                  )
                ) : w.result !== undefined ? (
                  <span className="haru-debug-value" title={w.result}>
                    {w.result}
                    {w.truncated ? ' …' : ''}
                  </span>
                ) : (
                  <span className="haru-debug-dim">pending</span>
                )}
                <button
                  className="haru-debug-icon-btn"
                  onClick={() => removeWatch(w.id)}
                  title="Remove watch"
                  aria-label={`Remove watch ${w.expression}`}
                >
                  <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} />
                </button>
              </div>
            ))
          )}
        </SectionBody>
      )}
    </section>
  );
}

// -- Breakpoints list --------------------------------------------------------

/**
 * The debuggee's own breakpoint list - the breakpoints Haru will send to the
 * adapter.
 *
 * Two things this list deliberately does NOT imply:
 *   - unticking a row does not disarm the breakpoint. The store rewrites local
 *     state only, and `toggleBreakpoint` pushes every line regardless of
 *     `enabled`, so a row marked off is still armed on the adapter. The
 *     checkbox title says so and a footnote spells it out whenever any row is
 *     marked off.
 *   - nothing here is "verified". `dap_set_breakpoints` answers with a
 *     per-line `verified` flag and every call site discards the reply, so a
 *     breakpoint that never bound to executable code is drawn exactly like one
 *     that did. Rather than drawing a green tick that means nothing, the list
 *     says that verification is not tracked.
 */
function BreakpointsSection({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const breakpoints = useDebugStore((s) => s.breakpoints);
  const toggleBp = useDebugStore((s) => s.toggleBreakpoint);
  const setEnabled = useDebugStore((s) => s.setBreakpointEnabled);
  const clearAll = useDebugStore((s) => s.clearAllBreakpoints);
  const openFile = useStore((s) => s.openFile);

  const grouped = useMemo(() => {
    return Object.entries(breakpoints)
      .map(([path, entries]) => ({
        path,
        base: path.split('/').pop() ?? path,
        entries: [...entries].sort((a, b) => a.line - b.line),
      }))
      .sort((a, b) => a.base.localeCompare(b.base));
  }, [breakpoints]);

  const total = grouped.reduce((n, g) => n + g.entries.length, 0);
  const disabled = grouped.reduce(
    (n, g) => n + g.entries.filter((e) => !e.enabled).length,
    0,
  );

  const jump = async (path: string, line: number) => {
    await openFile(path);
    window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path, line: line + 1 } }));
  };

  return (
    <section className="haru-debug-section">
      <SectionHeader
        icon={Bug01Icon}
        label="Breakpoints"
        count={total}
        open={open}
        onToggle={onToggle}
        actions={
          total > 0 && open ? (
            <button
              className="haru-debug-icon-btn"
              title="Remove all breakpoints"
              aria-label="Remove all breakpoints"
              onClick={(e) => {
                e.stopPropagation();
                clearAll();
              }}
            >
              <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.5} />
            </button>
          ) : undefined
        }
      />
      {open && (
        <SectionBody>
          {grouped.length === 0 ? (
            <EmptyState
              icon={Bug01Icon}
              sentence="No breakpoints yet."
              action={
                <button
                  className="haru-debug-btn"
                  onClick={() => void toggleBreakpointAtCurrentLine()}
                >
                  Toggle on the active line
                </button>
              }
            />
          ) : (
            <>
              {grouped.map((g) => (
                <div key={g.path} title={g.path}>
                  <div className="haru-debug-file-label">
                    {g.base}
                    <span className="haru-debug-dim">
                      {g.entries.filter((e) => e.enabled).length}/{g.entries.length}
                    </span>
                  </div>
                  {g.entries.map((e) => (
                    <div
                      key={`${g.path}:${e.line}`}
                      className="haru-debug-row"
                      style={{ color: e.enabled ? undefined : 'var(--text-faint)' }}
                    >
                      <input
                        type="checkbox"
                        checked={e.enabled}
                        onChange={(ev) => setEnabled(g.path, e.line, ev.target.checked)}
                        title={
                          e.enabled
                            ? 'Disable - marks it off here; the adapter keeps it armed'
                            : 'Enable'
                        }
                        aria-label={`Breakpoint at line ${e.line + 1} of ${g.base}`}
                        style={{ accentColor: 'var(--error)' }}
                      />
                      <span
                        className="haru-bp-jump"
                        onClick={() => void jump(g.path, e.line)}
                        role="button"
                        title={`${g.path}:${e.line + 1}`}
                      >
                        Line {e.line + 1}
                      </span>
                      <button
                        className="haru-debug-icon-btn"
                        title="Remove breakpoint"
                        aria-label={`Remove breakpoint at line ${e.line + 1} of ${g.base}`}
                        onClick={() => toggleBp(g.path, e.line)}
                      >
                        <PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} />
                      </button>
                    </div>
                  ))}
                </div>
              ))}
              <Note icon={InformationCircleIcon}>
                Haru does not read the adapter&apos;s verified flag, so a breakpoint that never bound
                to executable code looks exactly like one that did.
              </Note>
              {disabled > 0 && (
                <Note tone="warning" icon={Alert02Icon}>
                  {disabled} marked off here {disabled === 1 ? 'is' : 'are'} still armed on the
                  adapter - un-ticking only records intent locally. Remove the row to disarm it.
                </Note>
              )}
            </>
          )}
        </SectionBody>
      )}
    </section>
  );
}

// -- Panel root --------------------------------------------------------------

function DebugPanel() {
  const session = useDebugStore((s) => s.session);
  const [openSections, setOpenSections] = useState<Record<string, boolean>>({
    stack: true,
    variables: true,
    watch: true,
    breakpoints: true,
  });
  const toggleSection = (key: string) =>
    setOpenSections((prev) => ({ ...prev, [key]: !prev[key] }));

  useEffect(() => {
    void initDebugEvents();
  }, []);

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={{ duration: 0.16 }}
      className="haru-side-panel-body haru-debug-panel"
      style={{ display: 'flex', flexDirection: 'column', minHeight: 0, overflowY: 'auto' }}
    >
      <SessionStrip />
      <SessionControls />
      {session?.status === 'error' && session.error && (
        <div className="haru-debug-error-box">{session.error}</div>
      )}
      <LaunchBar />
      <CallStackSection open={openSections.stack} onToggle={() => toggleSection('stack')} />
      <VariablesSection open={openSections.variables} onToggle={() => toggleSection('variables')} />
      <WatchSection open={openSections.watch} onToggle={() => toggleSection('watch')} />
      <BreakpointsSection
        open={openSections.breakpoints}
        onToggle={() => toggleSection('breakpoints')}
      />
    </motion.div>
  );
}

export default memo(DebugPanel);