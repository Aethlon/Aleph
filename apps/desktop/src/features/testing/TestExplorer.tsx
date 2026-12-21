// Test explorer - the user-facing half of the Rust validator suite.
//
// `run_workspace_validation` already ran cargo/tsc/eslint; this view adds the
// test profile (cargo test / vitest / pytest) and turns the returned
// diagnostics into a navigable result list. It is intentionally a runner over
// the project's own tooling, not a bundled test engine.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  TestTubeIcon as TestTube01Icon,
  PlayIcon,
  ArrowClockwiseIcon as RefreshIcon,
  CheckIcon as Tick02Icon,
  XIcon as Cancel01Icon,
  WarningCircleIcon as AlertCircleIcon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { fsExists } from '../../lib/api/files';
import {
  runWorkspaceValidation,
  type ValidationDiagnostic,
} from '../../lib/api/validation';
import { Loader } from '../../packages/motion';
import './testing.css';

type Profile = 'test' | 'syntax' | 'full';

interface Target {
  label: string;
  dir: string;
}

const MANIFESTS = ['package.json', 'Cargo.toml', 'pyproject.toml', 'pytest.ini'];

function joinPath(parent: string, ...children: string[]): string {
  const sep = parent.includes('\\') ? '\\' : '/';
  return children.reduce(
    (base, child) => `${base.replace(/[\\/]+$/, '')}${sep}${child}`,
    parent,
  );
}

const PROFILES: Array<{ id: Profile; label: string; hint: string }> = [
  { id: 'test', label: 'Tests', hint: 'cargo test · vitest · pytest' },
  { id: 'syntax', label: 'Syntax', hint: 'cargo check · tsc' },
  { id: 'full', label: 'Full check', hint: 'cargo check · tsc · eslint' },
];

interface RunResult {
  success: boolean;
  errors: ValidationDiagnostic[];
  warnings: ValidationDiagnostic[];
  raw_output: string;
  profile: string;
}

function DiagnosticRow({ item, kind, root }: { item: ValidationDiagnostic; kind: 'error' | 'warning'; root: string }) {
  const absolute = item.file && !/^([A-Za-z]:[\\/]|\\\\|\/)/.test(item.file)
    ? joinPath(root, item.file)
    : item.file;
  const jump = () => {
    if (!absolute) return;
    void (async () => {
      try { await useStore.getState().openFile(absolute); } catch { /* already open */ }
      window.dispatchEvent(new CustomEvent('haru:goto-line', {
        detail: { path: absolute, line: item.line ?? 1, column: item.col ?? 1 },
      }));
    })();
  };
  return (
    <button className={`haru-test-diag ${kind}`} onClick={jump} disabled={!absolute} title={absolute ?? item.message}>
      <PhosphorIcon
        icon={kind === 'error' ? Cancel01Icon : Alert02Icon}
        size={12}
        strokeWidth={1.6}
        color="currentColor"
      />
      <span className="haru-test-diag-msg">{item.message}</span>
      <span className="haru-test-diag-loc">
        {absolute ? `${absolute.split(/[\\/]/).pop()}${item.line ? `:${item.line}` : ''}` : item.source}
      </span>
    </button>
  );
}

export default function TestExplorer() {
  const project = useHaruStore((s) => s.currentProject);
  const currentDir = useStore((s) => s.currentDir);
  const root = project?.path ?? currentDir ?? '';
  const trusted = project?.trusted !== false;
  const [profile, setProfile] = useState<Profile>('test');
  const [targets, setTargets] = useState<Target[]>([]);
  const [targetDir, setTargetDir] = useState(root);
  const [result, setResult] = useState<RunResult | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestRef = useRef(0);

  // Discover the roots that actually have a manifest. A monorepo commonly has
  // `apps/desktop/package.json` and `apps/desktop/src-tauri/Cargo.toml` while
  // the project root has neither; running the validator at the root would then
  // report a meaningless pass, so the target selector makes the real roots
  // explicit.
  useEffect(() => {
    if (!root) return;
    let live = true;
    void (async () => {
      const candidates: Target[] = [
        { label: 'Project', dir: root },
        { label: 'desktop', dir: joinPath(root, 'apps', 'desktop') },
        { label: 'src-tauri', dir: joinPath(root, 'apps', 'desktop', 'src-tauri') },
      ];
      const found: Target[] = [];
      for (const candidate of candidates) {
        const hits = await Promise.all(MANIFESTS.map((f) => fsExists(joinPath(candidate.dir, f)).catch(() => false)));
        if (hits.some(Boolean)) found.push(candidate);
      }
      if (!live) return;
      setTargets(found);
      setTargetDir((cur) => found.some((t) => t.dir === cur) ? cur : found[0]?.dir ?? root);
    })();
    return () => { live = false; };
  }, [root]);

  const run = useCallback(async (next: Profile = profile) => {
    if (!targetDir) return;
    if (!trusted) {
      setError('This workspace is not trusted. Trust it before running tests.');
      return;
    }
    const request = ++requestRef.current;
    setProfile(next);
    setRunning(true);
    setError(null);
    try {
      const nextResult = await runWorkspaceValidation(targetDir, next);
      if (request !== requestRef.current) return;
      setResult(nextResult);
    } catch (e) {
      if (request !== requestRef.current) return;
      setError(e instanceof Error ? e.message : String(e));
      setResult(null);
    } finally {
      if (request === requestRef.current) setRunning(false);
    }
  }, [targetDir, trusted, profile]);

  useEffect(() => {
    setResult(null);
    setError(null);
  }, [targetDir]);

  const counts = useMemo(() => ({
    errors: result?.errors.length ?? 0,
    warnings: result?.warnings.length ?? 0,
  }), [result]);

  return (
    <div className="haru-test">
      <header className="haru-test-header">
        <span className="haru-test-title">
          <PhosphorIcon icon={TestTube01Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
          Tests
        </span>
        <span className="haru-test-root" title={targetDir}>{targetDir || 'no project'}</span>
        {targets.length > 1 && (
          <div className="haru-test-targets">
            {targets.map((t) => (
              <button
                key={t.dir}
                className={`haru-test-target${t.dir === targetDir ? ' active' : ''}`}
                onClick={() => setTargetDir(t.dir)}
                disabled={running}
                title={t.dir}
                aria-pressed={t.dir === targetDir}
              >
                {t.label}
              </button>
            ))}
          </div>
        )}
        <span className="haru-test-spacer" />
        <div className="haru-test-profiles">
          {PROFILES.map((p) => (
            <button
              key={p.id}
              className={`haru-test-profile${profile === p.id ? ' active' : ''}`}
              onClick={() => setProfile(p.id)}
              title={p.hint}
              aria-pressed={profile === p.id}
            >
              {p.label}
            </button>
          ))}
        </div>
        <button className="haru-test-run" onClick={() => void run()} disabled={running || !targetDir || targets.length === 0 || !trusted} title={trusted ? 'Run selected profile' : 'Trust the workspace before running tests'}>
          {running
            ? <Loader variant="dots" size={3} gap={2} />
            : <PhosphorIcon icon={PlayIcon} size={13} strokeWidth={1.7} />}
          {running ? 'Running' : 'Run'}
        </button>
        <button className="haru-test-refresh" onClick={() => void run()} disabled={running || !targetDir || targets.length === 0 || !trusted} title="Re-run">
          <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.6} />
        </button>
      </header>

      {error && <div className="haru-test-error" role="alert"><PhosphorIcon icon={AlertCircleIcon} size={13} /> {error}</div>}

      <div className="haru-test-summary">
        {result ? (
          <>
            <span className={`haru-test-state ${result.success ? 'ok' : 'fail'}`}>
              <PhosphorIcon icon={result.success ? Tick02Icon : Cancel01Icon} size={13} strokeWidth={1.7} />
              {result.success ? 'Passed' : 'Failed'}
            </span>
            <span className="haru-test-count" data-tone="error">{counts.errors} errors</span>
            <span className="haru-test-count" data-tone="warning">{counts.warnings} warnings</span>
            <span className="haru-test-profile-name">{result.profile}</span>
          </>
        ) : (
          <span className="haru-test-idle">Choose a profile and run it against the open project.</span>
        )}
      </div>

      <div className="haru-test-body">
        {!trusted && (
          <div className="haru-test-clean">
            <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.4} color="var(--warning)" />
            <span>This workspace is in restricted mode.</span>
            <span className="haru-test-idle">Trust the workspace from the banner above the editor to run tests.</span>
          </div>
        )}
        {!running && trusted && targets.length === 0 && (
          <div className="haru-test-clean">
            <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.4} color="var(--warning)" />
            <span>No test manifest found at the project root, `apps/desktop/` or `apps/desktop/src-tauri/`.</span>
            <span className="haru-test-idle">Add package.json, Cargo.toml, pyproject.toml or pytest.ini to enable the runner.</span>
          </div>
        )}
        {running && (
          <div className="haru-test-running">
            <Loader variant="dots" size={4} gap={3} />
            <span>Running {PROFILES.find((p) => p.id === profile)?.hint}…</span>
          </div>
        )}
        {!running && result && result.errors.length > 0 && (
          <section className="haru-test-section">
            <div className="haru-test-section-title">Errors</div>
            {result.errors.map((d, i) => <DiagnosticRow key={`e:${i}`} item={d} kind="error" root={targetDir} />)}
          </section>
        )}
        {!running && result && result.warnings.length > 0 && (
          <section className="haru-test-section">
            <div className="haru-test-section-title">Warnings</div>
            {result.warnings.map((d, i) => <DiagnosticRow key={`w:${i}`} item={d} kind="warning" root={targetDir} />)}
          </section>
        )}
        {!running && result && result.success && result.errors.length === 0 && result.warnings.length === 0 && (
          <div className="haru-test-clean">
            <PhosphorIcon icon={Tick02Icon} size={24} strokeWidth={1.4} color="var(--success)" />
            <span>No diagnostics returned by this profile.</span>
          </div>
        )}
        {!running && result?.raw_output && (
          <section className="haru-test-section">
            <div className="haru-test-section-title">Raw output</div>
            <pre className="haru-test-raw">{result.raw_output}</pre>
          </section>
        )}
      </div>
    </div>
  );
}
