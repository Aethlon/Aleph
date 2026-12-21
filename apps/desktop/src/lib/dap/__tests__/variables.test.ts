// `${...}` substitution - the hazard this module exists to close.
//
// `defaultLaunchConfig` emits `cwd: "${workspaceFolder}"`, which is the correct
// on-disk spelling and the wrong thing to hand an adapter: the backend
// forwards the launch configuration verbatim (`#[serde(flatten)] extra`,
// `backend/src/dap/mod.rs:183-184`), so before this resolver existed the
// literal token was the working directory of the debuggee.
//
// The assertions are on the two properties that actually matter: every
// supported token resolves to a real value, and anything this build cannot
// resolve survives AS WRITTEN rather than becoming an empty string.
import { describe, it, expect } from 'vitest';
import {
  hasUnresolvedVariables,
  resolveCwd,
  resolveLaunchConfig,
  substituteVariables,
  type LaunchVariableContext,
} from '../variables';
import type { DapLaunchConfig } from '../../api/dap';

/** A root and an active file that both contain a space, because Windows. */
const CTX: LaunchVariableContext = {
  workspaceFolder: '/work/my project',
  file: '/work/my project/src/entry point.ts',
  env: { DEBUG: '1', EMPTY: '' },
};

describe('variables - the tokens a launch.json may use', () => {
  it('resolves workspaceFolder and its basename', () => {
    expect(substituteVariables('${workspaceFolder}', CTX)).toBe('/work/my project');
    expect(substituteVariables('${workspaceFolderBasename}', CTX)).toBe('my project');
  });

  it('resolves file and every file-derived form', () => {
    expect(substituteVariables('${file}', CTX)).toBe('/work/my project/src/entry point.ts');
    expect(substituteVariables('${fileBasename}', CTX)).toBe('entry point.ts');
    expect(substituteVariables('${fileBasenameNoExtension}', CTX)).toBe('entry point');
    expect(substituteVariables('${fileDirname}', CTX)).toBe('/work/my project/src');
    expect(substituteVariables('${fileDirnameBasename}', CTX)).toBe('src');
  });

  it('resolves cwd, falling back to the workspace when none is given', () => {
    expect(substituteVariables('${cwd}', { ...CTX, cwd: '/srv' })).toBe('/srv');
    expect(substituteVariables('${cwd}', CTX)).toBe('/work/my project');
  });

  it('resolves ${env:NAME}, including an empty value', () => {
    expect(substituteVariables('${env:DEBUG}', CTX)).toBe('1');
    // An env var set to the empty string is a real answer, not "absent".
    expect(substituteVariables('${env:EMPTY}', CTX)).toBe('');
  });

  it('resolves a token embedded in a larger string, spaces intact', () => {
    expect(substituteVariables('cd ${fileDirname} && node ${file}', CTX)).toBe(
      'cd /work/my project/src && node /work/my project/src/entry point.ts',
    );
  });

  it('resolves several tokens in one string', () => {
    expect(substituteVariables('${workspaceFolder}/x:${env:DEBUG}', CTX)).toBe(
      '/work/my project/x:1',
    );
  });

  it('resolves a repeated token every time', () => {
    expect(substituteVariables('${workspaceFolder}|${workspaceFolder}', CTX)).toBe(
      '/work/my project|/work/my project',
    );
  });

  it('handles backslash paths (Windows) without mangling the separator', () => {
    const win: LaunchVariableContext = {
      workspaceFolder: 'C:\\work\\my project',
      file: 'C:\\work\\my project\\src\\main.ts',
    };
    expect(substituteVariables('${file}', win)).toBe('C:\\work\\my project\\src\\main.ts');
    expect(substituteVariables('${fileBasename}', win)).toBe('main.ts');
    expect(substituteVariables('${fileDirname}', win)).toBe('C:\\work\\my project\\src');
    expect(substituteVariables('${workspaceFolderBasename}', win)).toBe('my project');
  });
});

describe('variables - what it refuses to resolve', () => {
  it('leaves an UNKNOWN token exactly as written', () => {
    // Blanking it to '' turns `--flag ${myVar}` into `--flag ` and silently
    // changes what the debuggee does. Leaving it keeps it visible.
    expect(substituteVariables('${notAToken}', CTX)).toBe('${notAToken}');
    expect(substituteVariables('${myFlag}', CTX)).toBe('${myFlag}');
    expect(substituteVariables('a ${nope} b ${workspaceFolder}', CTX)).toBe(
      'a ${nope} b /work/my project',
    );
  });

  it('leaves a KNOWN token alone when its value is unavailable', () => {
    const noFile: LaunchVariableContext = { workspaceFolder: '/w/p' };
    expect(substituteVariables('${file}', noFile)).toBe('${file}');
    expect(substituteVariables('${fileBasenameNoExtension}', noFile)).toBe(
      '${fileBasenameNoExtension}',
    );
    expect(substituteVariables('${workspaceFolderBasename}', {})).toBe('${workspaceFolderBasename}');
  });

  it('leaves an unset ${env:NAME} alone, and a bare ${env:}', () => {
    expect(substituteVariables('${env:NOPE}', CTX)).toBe('${env:NOPE}');
    expect(substituteVariables('${env:}', CTX)).toBe('${env:}');
    expect(substituteVariables('${env}', CTX)).toBe('${env}');
  });

  it('never touches a string with no token in it', () => {
    expect(substituteVariables('/plain/path.py', CTX)).toBe('/plain/path.py');
    expect(substituteVariables('', CTX)).toBe('');
  });

  it('reports unresolved tokens without claiming knowledge of the grammar', () => {
    expect(hasUnresolvedVariables('${workspaceFolder}')).toBe(true);
    expect(hasUnresolvedVariables('${anything}')).toBe(true);
    expect(hasUnresolvedVariables('/plain')).toBe(false);
    expect(hasUnresolvedVariables('cost: $5')).toBe(false);
  });
});

describe('variables - resolveLaunchConfig', () => {
  it('expands the shape defaultLaunchConfig synthesizes', () => {
    // The exact config `defaultLaunchConfig('/w/p', '/w/p/src/app.py')` builds.
    const synthesized: DapLaunchConfig = {
      name: 'Debug app.py',
      type: 'python',
      request: 'launch',
      program: '${workspaceFolder}/src/app.py',
      args: [],
      cwd: '${workspaceFolder}',
      stopOnEntry: false,
    };
    const out = resolveLaunchConfig(synthesized, { workspaceFolder: '/w/my project' });
    expect(out.cwd).toBe('/w/my project');
    expect(out.program).toBe('/w/my project/src/app.py');
  });

  it('expands args, runtimeArgs, envFile, runtimeExecutable and env values', () => {
    const cfg: DapLaunchConfig = {
      type: 'node',
      program: '${workspaceFolder}/src/index.js',
      args: ['--config', '${workspaceFolder}/cfg/my app.json', '--flag', '${unknown}'],
      runtimeExecutable: 'node',
      envFile: '${workspaceFolder}/.env',
      env: { ROOT: '${workspaceFolder}', LITERAL: '${notAToken}' },
    };
    const out = resolveLaunchConfig(cfg, { workspaceFolder: '/w/my project' });
    expect(out.args).toEqual([
      '--config',
      '/w/my project/cfg/my app.json',
      '--flag',
      '${unknown}',
    ]);
    expect(out.envFile).toBe('/w/my project/.env');
    expect(out.env).toEqual({ ROOT: '/w/my project', LITERAL: '${notAToken}' });
  });

  it('never expands the name - it is the picker label and the merge key', () => {
    const out = resolveLaunchConfig(
      { type: 'python', name: 'Debug ${fileBasename}' },
      { file: '/w/p/main.py' },
    );
    expect(out.name).toBe('Debug ${fileBasename}');
  });

  it('leaves env KEYS alone even when they look like tokens', () => {
    const out = resolveLaunchConfig(
      { type: 'python', env: { '${env:DEBUG}': 'x' } },
      { env: { DEBUG: '1' } },
    );
    expect(out.env).toEqual({ '${env:DEBUG}': 'x' });
  });

  it('leaves non-string values alone', () => {
    const out = resolveLaunchConfig(
      { type: 'python', stopOnEntry: true, port: 5678, justMyCode: false },
      {},
    );
    expect(out.stopOnEntry).toBe(true);
    expect(out.port).toBe(5678);
    expect(out.justMyCode).toBe(false);
  });

  it('does not mutate the caller’s object (Restart re-launches it)', () => {
    const cfg: DapLaunchConfig = { type: 'python', cwd: '${workspaceFolder}', args: ['${cwd}'] };
    resolveLaunchConfig(cfg, { workspaceFolder: '/w/p' });
    expect(cfg.cwd).toBe('${workspaceFolder}');
    expect(cfg.args).toEqual(['${cwd}']);
  });

  it('expands adapter-specific keys a VS Code launch.json carries', () => {
    const out = resolveLaunchConfig(
      { type: 'python', module: 'my.pkg', pythonPath: '${workspaceFolder}/.venv/bin/python' },
      { workspaceFolder: '/w/p' },
    );
    expect(out.pythonPath).toBe('/w/p/.venv/bin/python');
    expect(out.module).toBe('my.pkg');
  });

  it('resolves ${cwd} inside args against the config’s own cwd', () => {
    const cfg: DapLaunchConfig = { type: 'node', args: ['--root', '${cwd}/pkg'] };
    const out = resolveLaunchConfig(cfg, { cwd: '/srv/app' });
    expect(out.args).toEqual(['--root', '/srv/app/pkg']);
  });
});

describe('variables - resolveCwd', () => {
  it('expands a cwd written with tokens and passes a plain one through', () => {
    expect(resolveCwd('${workspaceFolder}/sub', CTX)).toBe('/work/my project/sub');
    expect(resolveCwd('/abs', CTX)).toBe('/abs');
    expect(resolveCwd(undefined, CTX)).toBeUndefined();
  });
});