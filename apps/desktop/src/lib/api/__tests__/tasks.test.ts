import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  detectCargoTargets,
  detectCMakeTargets,
  detectComposerTasks,
  detectGoTargets,
  detectGradleTasks,
  detectMakeTargets,
  detectMavenModules,
  detectNodeScripts,
  detectPythonTasks,
  detectTasks,
  mergeTasks,
  tasksFilePath,
  type TaskDef,
} from '../tasks';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
// `sandboxRoot` pulls the project store in; the tests drive paths directly.
vi.mock('../files', () => ({ sandboxRoot: () => 'C:/proj' }));

const ROOT = 'C:/proj';
const norm = (p: string) => p.replace(/\\/g, '/');

/** Build an `invoke` mock backed by a virtual project tree. */
function mockProject(files: Record<string, string>) {
  invokeMock.mockImplementation((cmd: string, args: Record<string, string>) => {
    const path = norm(args?.path ?? '');
    if (cmd === 'fs_exists') {
      if (!(path in files)) return Promise.reject(new Error('not found'));
      return Promise.resolve(true);
    }
    if (cmd === 'read_file') {
      if (!(path in files)) return Promise.reject(new Error('not found'));
      return Promise.resolve(files[path]);
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

const byLabel = (tasks: TaskDef[]) => new Map(tasks.map((t) => [t.label, t]));

beforeEach(() => {
  invokeMock.mockReset();
});

// -- Individual detectors -----------------------------------------------------

describe('detectNodeScripts', () => {
  it('maps every package.json script to a runnable command', () => {
    const pkg = JSON.stringify({ scripts: { dev: 'vite', build: 'tsc && vite build', test: 'vitest' } });
    const out = detectNodeScripts(pkg, 'npm');
    expect(out.map((t) => t.label)).toEqual(['dev', 'build', 'test']);
    expect(byLabel(out).get('dev')).toMatchObject({ command: 'npm run dev', group: 'run' });
    expect(byLabel(out).get('build')).toMatchObject({ command: 'npm run build', group: 'build' });
    expect(byLabel(out).get('test')?.group).toBe('test');
  });

  it('honours the detected package manager', () => {
    const pkg = JSON.stringify({ scripts: { build: 'vite build' } });
    expect(detectNodeScripts(pkg, 'pnpm')[0].command).toBe('pnpm run build');
    expect(detectNodeScripts(pkg, 'yarn')[0].command).toBe('yarn run build');
  });

  it('leaves unmapped scripts ungrouped instead of guessing', () => {
    const out = detectNodeScripts(JSON.stringify({ scripts: { weird: 'x' } }), 'npm');
    expect(out[0].group).toBeNull();
  });

  it('returns nothing for missing or malformed manifests', () => {
    expect(detectNodeScripts(null, 'npm')).toEqual([]);
    expect(detectNodeScripts('{ not json', 'npm')).toEqual([]);
    expect(detectNodeScripts(JSON.stringify({}), 'npm')).toEqual([]);
    expect(detectNodeScripts(JSON.stringify({ scripts: { a: '   ' } }), 'npm')).toEqual([]);
  });
});

describe('detectCargoTargets', () => {
  it('seeds a single cargo run for a lib-only crate', () => {
    const cargo = '[package]\nname = "demo"\n\n[lib]\npath = "src/lib.rs"\n';
    const out = detectCargoTargets(cargo);
    expect(out).toHaveLength(1);
    expect(out[0]).toMatchObject({ label: 'run', command: 'cargo run --bin demo', group: 'run' });
  });

  it('seeds one run task per [[bin]] when several exist', () => {
    const cargo = '[package]\nname = "demo"\n\n[[bin]]\nname = "api"\n\n[[bin]]\nname = "cli"\n';
    const out = detectCargoTargets(cargo);
    expect(out.map((t) => t.command)).toEqual(['cargo run --bin api', 'cargo run --bin cli']);
  });

  it('does not invent a run target without a bin or lib', () => {
    expect(detectCargoTargets('[package]\nname = "demo"\n')).toEqual([]);
    expect(detectCargoTargets(null)).toEqual([]);
  });
});

describe('detectGoTargets', () => {
  it('only offers go run when a main package exists', () => {
    expect(detectGoTargets(true)).toEqual([{ label: 'run', command: 'go run .', group: 'run' }]);
    expect(detectGoTargets(false)).toEqual([]);
  });
});

describe('detectPythonTasks', () => {
  it('reads [project.scripts] and merges it with the pytest task', () => {
    const pyproject = ['[project]', 'name = "x"', '', '[project.scripts]', 'serve = "x.cli:main"', 'lint = "ruff check"'].join('\n');
    const out = detectPythonTasks(pyproject, true);
    const m = byLabel(out);
    expect(m.get('test')?.command).toBe('python -m pytest');
    expect(m.get('serve')).toMatchObject({ command: 'x.cli:main', group: 'run' });
    expect(m.get('lint')?.group).toBe('test');
  });

  it('stops at the end of the scripts table', () => {
    const pyproject = ['[project.scripts]', 'a = "x"', '', '[tool.other]', 'b = "y"'].join('\n');
    expect(detectPythonTasks(pyproject, false).map((t) => t.label)).toEqual(['a']);
  });
});

describe('detectComposerTasks', () => {
  it('maps composer scripts and the phpunit runner', () => {
    const composer = JSON.stringify({ scripts: { test: 'phpunit', serve: 'php -S' } });
    const out = detectComposerTasks(composer, true);
    const m = byLabel(out);
    // The dedicated phpunit task is merged over the composer "test" script.
    expect(m.get('test')?.command).toBe('vendor/bin/phpunit');
    expect(m.get('serve')?.command).toBe('composer run-script serve');
  });
});

describe('detectMavenModules', () => {
  it('emits one package task per module plus a test task', () => {
    const pom = '<project><modules><module>api</module><module>core</module></modules></project>';
    const out = detectMavenModules(pom);
    expect(out).toHaveLength(3);
    expect(out[0]).toMatchObject({ label: 'maven: package (api)', cwd: 'api', group: 'build' });
    expect(out[2].label).toBe('maven: test');
    expect(out[2].cwd).toBeUndefined();
  });

  it('falls back to the root project when no modules are declared', () => {
    const out = detectMavenModules('<project></project>');
    expect(out.map((t) => t.command)).toEqual(['mvn package', 'mvn test']);
  });
});

describe('detectGradleTasks', () => {
  it('emits one build task per included project', () => {
    const settings = "rootProject.name = 'x'\ninclude ':app'\ninclude ':lib'\n";
    const out = detectGradleTasks(settings);
    expect(out[0]).toMatchObject({ label: 'gradle: :app:build', command: 'gradle -p app build' });
    expect(out).toHaveLength(3);
  });

  it('falls back to the root build when nothing is included', () => {
    expect(detectGradleTasks("rootProject.name = 'x'").map((t) => t.command)).toEqual([
      'gradle build',
      'gradle test',
    ]);
    expect(detectGradleTasks(null)).toEqual([]);
  });
});

describe('detectMakeTargets', () => {
  it('parses real targets and ignores recipes, vars and dot targets', () => {
    const makefile = [
      'CC = gcc',
      '.PHONY: build test',
      'build:',
      '\t$(CC) -o app main.c',
      'test: build',
      '\t./run-tests.sh',
      'all: build test',
      '',
      '# commented: not a target',
    ].join('\n');
    const out = detectMakeTargets(makefile);
    expect(out.map((t) => t.label)).toEqual(['make build', 'make test', 'make all']);
    expect(byLabel(out).get('make build')?.command).toBe('make build');
  });

  it('returns nothing for a missing Makefile', () => {
    expect(detectMakeTargets(null)).toEqual([]);
  });
});

describe('detectCMakeTargets', () => {
  it('derives a build target per add_executable / add_library', () => {
    const cmake = 'add_executable(app main.cpp)\nadd_library(core lib.cpp)\n';
    const out = detectCMakeTargets(cmake);
    expect(out.map((t) => t.command)).toEqual([
      'cmake --build build --target app',
      'cmake --build build --target core',
    ]);
    expect(out[0]?.cwd).toBe('build');
  });
});

// -- Merging ------------------------------------------------------------------

describe('mergeTasks', () => {
  it('collapses same-name tasks from different sources into one entry', () => {
    const merged = mergeTasks([
      { label: 'build', command: 'cargo build', group: 'build' },
      { label: 'test', command: 'cargo test', group: 'test' },
      { label: 'build', command: 'make', group: 'build', cwd: 'sub' },
    ]);
    expect(merged).toHaveLength(2);
    // First writer keeps its command; the later entry may only fill gaps.
    expect(byLabel(merged).get('build')).toMatchObject({ command: 'cargo build', cwd: 'sub' });
  });

  it('drops entries with no label or no command', () => {
    expect(mergeTasks([{ label: '', command: 'x' }, { label: 'y', command: '  ' }])).toEqual([]);
  });

  it('preserves insertion order', () => {
    const merged = mergeTasks([
      { label: 'b', command: '1' },
      { label: 'a', command: '2' },
    ]);
    expect(merged.map((t) => t.label)).toEqual(['b', 'a']);
  });
});

// -- End-to-end project detection ---------------------------------------------

describe('detectTasks', () => {
  it('seeds a node project from package.json alone', async () => {
    mockProject({
      'C:/proj/package.json': JSON.stringify({ scripts: { dev: 'vite', build: 'vite build' } }),
    });
    const tasks = await detectTasks(ROOT);
    const m = byLabel(tasks);
    expect(m.get('dev')?.command).toBe('npm run dev');
    expect(m.get('build')?.command).toBe('npm run build');
    // No Cargo.toml / Makefile ? no cargo or make tasks.
    expect(tasks.some((t) => t.command.includes('cargo'))).toBe(false);
    expect(tasks.some((t) => t.command.startsWith('make '))).toBe(false);
  });

  it('seeds a mixed project from every manifest present, deduplicated', async () => {
    mockProject({
      'C:/proj/Cargo.toml': '[package]\nname = "demo"\n\n[lib]\npath = "src/lib.rs"\n',
      'C:/proj/package.json': JSON.stringify({ scripts: { build: 'vite build', test: 'vitest' } }),
      'C:/proj/Makefile': 'build:\n\tcargo build\ntest:\n\tcargo test\n',
      'C:/proj/pnpm-lock.yaml': '',
    });
    const tasks = await detectTasks(ROOT);
    const m = byLabel(tasks);
    expect(m.get('build')?.command).toBe('pnpm run build'); // npm scripts win the label
    expect(m.get('test')?.command).toBe('pnpm run test');
    expect(m.get('run')?.command).toBe('cargo run --bin demo');
    // Labels are unique across the three sources.
    expect(new Set(tasks.map((t) => t.label)).size).toBe(tasks.length);
    expect(tasks.some((t) => t.label === 'make build')).toBe(true);
  });

  it('seeds a go project only when main.go exists', async () => {
    mockProject({ 'C:/proj/go.mod': 'module demo\n\ngo 1.22\n' });
    expect((await detectTasks(ROOT)).some((t) => t.label === 'run')).toBe(false);

    mockProject({ 'C:/proj/go.mod': 'module demo\n', 'C:/proj/main.go': 'package main' });
    expect(byLabel(await detectTasks(ROOT)).get('run')?.command).toBe('go run .');
  });

  it('returns an empty list for a project with no recognised manifest', async () => {
    mockProject({ 'C:/proj/README.md': '# hi' });
    expect(await detectTasks(ROOT)).toEqual([]);
  });
});

describe('tasksFilePath', () => {
  it('points at .haru/tasks.json under the project root', () => {
    expect(tasksFilePath('C:/proj')).toBe('C:/proj/.haru/tasks.json');
    expect(tasksFilePath('C:/proj/')).toBe('C:/proj/.haru/tasks.json');
  });
});
