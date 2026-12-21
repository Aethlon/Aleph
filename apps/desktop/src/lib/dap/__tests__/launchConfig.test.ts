import { describe, it, expect, beforeEach } from 'vitest';
import {
  adapterForExtension,
  defaultLaunchConfig,
  detectEntryPoint,
  HARU_LAUNCH_JSON_RELATIVE,
  LAUNCH_BACKUP_SUFFIX,
  LAUNCH_JSON_VERSION,
  launchJsonPath,
  launchJsonPathFor,
  launchRelativeFor,
  mergeLaunchConfig,
  parseLaunchConfigText,
  parseLaunchValue,
  pickBackupPath,
  readLaunchConfigFile,
  relativeToRoot,
  serializeLaunchConfig,
  stripJsonc,
  stripTrailingCommas,
  writeLaunchConfigFile,
  type LaunchFileSystem,
} from '../launchConfig';
import type { DapLaunchConfig } from '../../api/dap';

/** In-memory FS. `files` is keyed by the exact path string produced. */
function makeFs(initial: Record<string, string> = {}): LaunchFileSystem & {
  files: Record<string, string>;
  dirs: string[];
  writes: string[];
} {
  const files: Record<string, string> = { ...initial };
  const dirs: string[] = [];
  const writes: string[] = [];
  return {
    files,
    dirs,
    writes,
    async exists(p) {
      return p in files;
    },
    async read(p) {
      if (!(p in files)) throw new Error(`ENOENT: ${p}`);
      return files[p];
    },
    async readIfExists(p) {
      return p in files ? files[p] : null;
    },
    async write(p, content) {
      files[p] = content;
      writes.push(p);
    },
    async mkdir(p) {
      dirs.push(p);
    },
  };
}

const ROOT = '/work/proj';
const PATH = launchJsonPath(ROOT);
const DIR = launchJsonPath(ROOT).replace(/[\\/]launch\.json$/, '');

function cfg(partial: Partial<DapLaunchConfig> & { name: string }): DapLaunchConfig {
  return { type: 'python', request: 'launch', program: 'main.py', ...partial };
}

// -- JSONC -------------------------------------------------------------------

describe('launchConfig - stripJsonc', () => {
  it('removes line and block comments', () => {
    const out = stripJsonc(`{
      // the adapter
      "type": "python", /* inline */
      "name": "x"
    }`);
    expect(JSON.parse(out)).toEqual({ type: 'python', name: 'x' });
  });

  it('does NOT touch a // inside a string', () => {
    const out = stripJsonc('{"program": "https://example.com/x", "cwd": "/*not a comment*/"}');
    expect(JSON.parse(out)).toEqual({
      program: 'https://example.com/x',
      cwd: '/*not a comment*/',
    });
  });

  it('does not treat a quote inside a comment as a string', () => {
    const out = stripJsonc(`{ // it's fine
      "type": "python" }`);
    expect(JSON.parse(out)).toEqual({ type: 'python' });
  });

  it('removes trailing commas', () => {
    expect(stripJsonc('{"a": 1,}')).toBe('{"a": 1}');
    expect(stripJsonc('[1, 2, ]')).toBe('[1, 2 ]');
  });

  it('keeps a comma that is not trailing', () => {
    expect(stripTrailingCommas('{"a": 1, "b": 2}')).toBe('{"a": 1, "b": 2}');
  });

  it('handles escaped quotes inside strings', () => {
    const out = stripJsonc('{"name": "a \\" // b", "n": 1}');
    expect(JSON.parse(out)).toEqual({ name: 'a " // b', n: 1 });
  });

  it('leaves an unterminated block comment alone but still parses the rest', () => {
    const out = stripJsonc('{"a": 1} /* never closed');
    expect(out.startsWith('{"a": 1}')).toBe(true);
  });
});

// -- Parse -------------------------------------------------------------------

describe('launchConfig - parseLaunchConfigText', () => {
  it('reads a real-world VS Code file', () => {
    const text = `{
      // Use IntelliSense to learn about possible attributes.
      "version": "0.2.0",
      "configurations": [
        {
          "type": "debugpy",
          "request": "launch",
          "name": "Launch file",
          "program": "\${file}",
        },
      ],
    }`;
    const parsed = parseLaunchConfigText(text);
    expect(parsed.ok).toBe(true);
    expect(parsed.configs).toHaveLength(1);
    expect(parsed.configs[0].name).toBe('Launch file');
  });

  it('treats an empty file and a version-only file as valid and empty', () => {
    expect(parseLaunchConfigText('')).toMatchObject({ ok: true, configs: [] });
    expect(parseLaunchConfigText('   ')).toMatchObject({ ok: true, configs: [] });
    expect(parseLaunchConfigText('{"version": 0}')).toMatchObject({ ok: true, configs: [] });
  });

  it('reports a syntax error instead of throwing', () => {
    const parsed = parseLaunchConfigText('{ this is not json');
    expect(parsed.ok).toBe(false);
    expect(parsed.error).toBeTruthy();
    expect(parsed.configs).toEqual([]);
  });

  it('rejects a non-object document and a non-array configurations', () => {
    expect(parseLaunchValue([1, 2]).ok).toBe(false);
    expect(parseLaunchValue({ configurations: {} }).ok).toBe(false);
  });

  it('drops entries that are not configurations (no `type`)', () => {
    const parsed = parseLaunchValue({ version: 0, configurations: [cfg({ name: 'ok' }), { name: 'x' }] });
    expect(parsed.configs.map((c) => c.name)).toEqual(['ok']);
  });

  it('round-trips through serialize', () => {
    const parsed = parseLaunchConfigText(serializeLaunchConfig([cfg({ name: 'A' })]));
    expect(parsed.ok).toBe(true);
    expect(parsed.configs[0].name).toBe('A');
    expect(parsed.version).toBe(LAUNCH_JSON_VERSION);
  });
});

// -- Defaults ----------------------------------------------------------------

describe('launchConfig - defaults', () => {
  it('maps extensions to backend adapter ids', () => {
    expect(adapterForExtension('/a/main.py')).toBe('python');
    expect(adapterForExtension('/a/App.tsx')).toBe('node');
    expect(adapterForExtension('/a/lib.rs')).toBe('lldb');
    expect(adapterForExtension('/a/main.go')).toBe('delve');
    expect(adapterForExtension('/a/notes.md')).toBeNull();
  });

  it('derives a config from the program path, workspace-relative', () => {
    const c = defaultLaunchConfig(ROOT, '/work/proj/src/app.py');
    expect(c).toMatchObject({
      type: 'python',
      request: 'launch',
      program: '${workspaceFolder}/src/app.py',
      name: 'Debug app.py',
    });
  });

  it('falls back to a python entry point when no program is known', () => {
    expect(defaultLaunchConfig(ROOT)).toMatchObject({ type: 'python', program: 'main.py' });
  });

  it('relativeToRoot keeps an outside path absolute', () => {
    expect(relativeToRoot(ROOT, '/other/x.py')).toBe('/other/x.py');
    expect(relativeToRoot(ROOT, 'sub/x.py')).toBe('${workspaceFolder}/sub/x.py');
  });

  it('detects an entry point by probing the project', async () => {
    // jsdom's userAgent is not Windows, so paths are built with '/'.
    const fs = makeFs({ [`${ROOT}/src/index.ts`]: '' });
    const found = await detectEntryPoint(ROOT, fs);
    // index.js is probed first and is absent, so the real one wins.
    expect(found).toEqual({ file: 'src/index.ts', type: 'node' });
    expect(await detectEntryPoint(ROOT, makeFs())).toBeUndefined();
  });
});

// -- Merge -------------------------------------------------------------------

describe('launchConfig - mergeLaunchConfig', () => {
  const existing = [cfg({ name: 'A' }), cfg({ name: 'B', type: 'node', program: 'b.js' })];

  it('replaces by name, keeping position', () => {
    const out = mergeLaunchConfig(existing, cfg({ name: 'A', program: 'a2.py' }));
    expect(out).toHaveLength(2);
    expect(out[0].program).toBe('a2.py');
    expect(out[1].name).toBe('B');
  });

  it('appends an unknown name', () => {
    const out = mergeLaunchConfig(existing, cfg({ name: 'C' }));
    expect(out.map((c) => c.name)).toEqual(['A', 'B', 'C']);
  });

  it('appends a config with no name rather than matching everything', () => {
    const out = mergeLaunchConfig(existing, { type: 'python' });
    expect(out).toHaveLength(3);
  });

  it('does not mutate the input', () => {
    const before = JSON.stringify(existing);
    mergeLaunchConfig(existing, cfg({ name: 'A', program: 'zzz' }));
    expect(JSON.stringify(existing)).toBe(before);
  });
});

// -- Read --------------------------------------------------------------------

describe('launchConfig - readLaunchConfigFile', () => {
  it('an absent file synthesises a default and does NOT write anything', async () => {
    const fs = makeFs();
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.exists).toBe(false);
    expect(file.synthesized).toBe(true);
    expect(file.valid).toBe(true);
    expect(file.configs).toHaveLength(1);
    expect(fs.writes).toEqual([]);
    expect(fs.dirs).toEqual([]);
  });

  it('reads an existing file, comments and all', async () => {
    const fs = makeFs({
      [PATH]: `{\n  // mine\n  "version": 0,\n  "configurations": [\n    { "type": "node", "name": "Run", "request": "launch", "program": "index.js" }\n  ]\n}`,
    });
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.exists).toBe(true);
    expect(file.synthesized).toBe(false);
    expect(file.configs[0].name).toBe('Run');
    // The path reported is the one that answered, which is what a write reuses.
    expect(file.path).toBe(PATH);
  });

  it('falls back to .haru/launch.json when there is no .vscode one', async () => {
    const haruPath = launchJsonPathFor(ROOT, HARU_LAUNCH_JSON_RELATIVE);
    const fs = makeFs({
      [haruPath]: '{"version":0,"configurations":[{"type":"python","name":"Haru only"}]}',
    });
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.exists).toBe(true);
    expect(file.path).toBe(haruPath);
    expect(file.configs.map((c) => c.name)).toEqual(['Haru only']);
  });

  it('prefers .vscode/launch.json when a project has both', async () => {
    const haruPath = launchJsonPathFor(ROOT, HARU_LAUNCH_JSON_RELATIVE);
    const fs = makeFs({
      [PATH]: '{"version":0,"configurations":[{"type":"node","name":"vscode one"}]}',
      [haruPath]: '{"version":0,"configurations":[{"type":"node","name":"haru one"}]}',
    });
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.path).toBe(PATH);
    expect(file.configs.map((c) => c.name)).toEqual(['vscode one']);
  });

  it('a missing file is synthesised, not an error, at the .vscode path', async () => {
    const fs = makeFs();
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.exists).toBe(false);
    expect(file.synthesized).toBe(true);
    expect(file.valid).toBe(true);
    expect(file.error).toBeUndefined();
    expect(file.path).toBe(PATH);
  });

  it('launchRelativeFor recognises both known paths and nothing else', () => {
    expect(launchRelativeFor(ROOT, PATH)).toBe('.vscode/launch.json');
    expect(launchRelativeFor(ROOT, launchJsonPathFor(ROOT, HARU_LAUNCH_JSON_RELATIVE))).toBe(
      HARU_LAUNCH_JSON_RELATIVE,
    );
    expect(launchRelativeFor(ROOT, `${ROOT}/settings.json`)).toBeNull();
  });

  it('an existing but broken file is reported as invalid, not thrown', async () => {
    const fs = makeFs({ [PATH]: '{ nope' });
    const file = await readLaunchConfigFile(ROOT, fs);
    expect(file.exists).toBe(true);
    expect(file.valid).toBe(false);
    expect(file.error).toBeTruthy();
    expect(file.configs).toEqual([]);
  });
});

// -- Write -------------------------------------------------------------------

describe('launchConfig - writeLaunchConfigFile - refuse to clobber', () => {
  it('creates the file when it does not exist, with no backup and no force', async () => {
    const fs = makeFs();
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'New' }), fs);
    expect(res.ok).toBe(true);
    expect(res.created).toBe(true);
    expect(res.refusal).toBeUndefined();
    expect(res.backupPath).toBeUndefined();
    expect(fs.dirs).toEqual([DIR]);
    expect(fs.writes).toEqual([PATH]);
    expect(parseLaunchConfigText(fs.files[PATH]).configs[0].name).toBe('New');
  });

  it('REFUSES an existing file when force was not given, and writes nothing', async () => {
    const original = '{"version":0,"configurations":[{"type":"python","name":"Mine"}]}';
    const fs = makeFs({ [PATH]: original });
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'Haru' }), fs);
    expect(res.ok).toBe(false);
    expect(res.refusal).toBe('exists');
    expect(res.created).toBe(false);
    expect(res.message).toContain('overwrite');
    expect(fs.writes).toEqual([]);
    expect(fs.files[PATH]).toBe(original);
  });

  it('overwrites WITH force only after copying the exact previous bytes to a backup', async () => {
    const original = '{\n  // hand written\n  "version": 0,\n  "configurations": [{"type":"python","name":"Mine"}]\n}\n';
    const fs = makeFs({ [PATH]: original });
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'Mine', program: 'new.py' }), fs, {
      force: true,
    });
    expect(res.ok).toBe(true);
    expect(res.created).toBe(false);
    expect(res.backupPath).toBe(`${PATH}${LAUNCH_BACKUP_SUFFIX}`);
    // The backup is byte-exact, comments and all.
    expect(fs.files[`${PATH}${LAUNCH_BACKUP_SUFFIX}`]).toBe(original);
    expect(fs.writes[0]).toBe(res.backupPath);
    expect(parseLaunchConfigText(fs.files[PATH]).configs[0]).toMatchObject({
      name: 'Mine',
      program: 'new.py',
    });
  });

  it('the merge on overwrite keeps the user’s OTHER configurations', async () => {
    const fs = makeFs({
      [PATH]: '{"version":0,"configurations":[{"type":"python","name":"Mine"},{"type":"node","name":"Web"}]}',
    });
    await writeLaunchConfigFile(ROOT, cfg({ name: 'Mine', program: 'x.py' }), fs, { force: true });
    const parsed = parseLaunchConfigText(fs.files[PATH]);
    expect(parsed.configs.map((c) => c.name)).toEqual(['Mine', 'Web']);
  });

  // THE REGRESSION THIS EXISTS FOR. `writeLaunchConfigFile` called
  // `serializeLaunchConfig(configs, version)` with no `rest`, so every key it
  // did not own - `compounds` above all - was deleted on every save, while the
  // function's own comment claimed they round-tripped. The assertion is on the
  // BYTES ON DISK after a read-modify-write, not on the merge helper, because
  // the merge was never the broken part.
  it('a read-modify-write keeps compounds, inputs and unknown top-level keys', async () => {
    const original = [
      '{',
      '  "version": "0.2.0",',
      '  "configurations": [',
      '    { "type": "python", "name": "Mine", "program": "main.py" }',
      '  ],',
      '  "compounds": [{ "name": "all", "configurations": ["Mine"] }],',
      '  "inputs": [{ "id": "pickFile", "type": "promptString", "description": "file" }],',
      '  "presentation": { "group": "1" },',
      '  "notes": "hand written, do not delete"',
      '}',
    ].join('\n');
    const fs = makeFs({ [PATH]: original });

    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'Mine', program: 'new.py' }), fs, {
      force: true,
    });
    expect(res.ok).toBe(true);

    const written = JSON.parse(stripJsonc(fs.files[PATH])) as Record<string, unknown>;
    expect(written.compounds).toEqual([{ name: 'all', configurations: ['Mine'] }]);
    expect(written.inputs).toEqual([
      { id: 'pickFile', type: 'promptString', description: 'file' },
    ]);
    expect(written.presentation).toEqual({ group: '1' });
    expect(written.notes).toBe('hand written, do not delete');
    // And the one edit we DID ask for landed, without losing the others.
    expect((written.configurations as DapLaunchConfig[])[0]).toMatchObject({
      name: 'Mine',
      program: 'new.py',
    });
  });

  it('parse captures the unknown top-level keys it does not own', () => {
    const parsed = parseLaunchValue({
      version: 0,
      configurations: [cfg({ name: 'A' })],
      compounds: [{ name: 'x' }],
      inputs: [],
    });
    expect(parsed.rest).toEqual({ compounds: [{ name: 'x' }], inputs: [] });
    // Re-emitting with that rest is what keeps them; round trip asserted.
    const again = parseLaunchConfigText(serializeLaunchConfig(parsed.configs, parsed.version, parsed.rest));
    expect(again.rest).toEqual({ compounds: [{ name: 'x' }], inputs: [] });
  });

  it('a file with no extra keys round-trips to no extra keys', () => {
    const parsed = parseLaunchConfigText('{"version":0,"configurations":[]}');
    expect(parsed.rest).toEqual({});
  });

  it('DEFAULTS to the .vscode file when no explicit relative is given', async () => {
    // `launchJsonPath` / `launchJsonDir` keep their original meaning so the
    // existing store tests and callers are unaffected by the .haru fallback.
    const haruPath = launchJsonPathFor(ROOT, HARU_LAUNCH_JSON_RELATIVE);
    const fs = makeFs({ [haruPath]: '{"version":0,"configurations":[]}' });
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'New' }), fs);
    expect(res.ok).toBe(true);
    expect(res.path).toBe(PATH);
    expect(fs.dirs).toEqual([DIR]);
  });

  it('writes into the .haru file when that is where the project keeps them', async () => {
    const haruPath = launchJsonPathFor(ROOT, HARU_LAUNCH_JSON_RELATIVE);
    const haruDir = haruPath.replace(/[\\/]launch\.json$/, '');
    const fs = makeFs({ [haruPath]: '{"version":0,"configurations":[]}' });

    // `relative` is what the store passes after a read found the .haru file.
    // Without it the write would create a second, empty .vscode/launch.json.
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'Haru' }), fs, {
      force: true,
      relative: HARU_LAUNCH_JSON_RELATIVE,
    });
    expect(res.ok).toBe(true);
    expect(res.path).toBe(haruPath);
    expect(fs.dirs).toEqual([haruDir]);
    expect(fs.files[PATH]).toBeUndefined();
    expect(parseLaunchConfigText(fs.files[haruPath]).configs[0].name).toBe('Haru');
  });

  it('an unparseable file is still backed up rather than silently destroyed', async () => {
    const original = '{ this is not json at all';
    const fs = makeFs({ [PATH]: original });
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'Fixed' }), fs, { force: true });
    expect(res.ok).toBe(true);
    expect(fs.files[res.backupPath!]).toBe(original);
    expect(parseLaunchConfigText(fs.files[PATH]).configs[0].name).toBe('Fixed');
  });

  it('refuses with unreadable when the file exists but cannot be read', async () => {
    const fs = makeFs({ [PATH]: 'anything' });
    fs.readIfExists = async () => {
      throw new Error('EACCES');
    };
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'X' }), fs, { force: true });
    expect(res.ok).toBe(false);
    expect(res.refusal).toBe('unreadable');
    expect(fs.writes).toEqual([]);
  });

  it('falls back to read() when the fs has no readIfExists', async () => {
    const fs = makeFs({ [PATH]: 'old' });
    const noReadIfExists: LaunchFileSystem = {
      exists: (p) => fs.exists(p),
      read: async () => {
        throw new Error('EIO');
      },
      write: (p, c) => fs.write(p, c),
      mkdir: (p) => fs.mkdir(p),
    };
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'X' }), noReadIfExists, {
      force: true,
    });
    expect(res.ok).toBe(false);
    expect(res.refusal).toBe('unreadable');
  });

  it('never overwrites an earlier backup', async () => {
    const fs = makeFs({ [PATH]: 'v2', [`${PATH}${LAUNCH_BACKUP_SUFFIX}`]: 'v1' });
    const res = await writeLaunchConfigFile(ROOT, cfg({ name: 'X' }), fs, { force: true });
    expect(res.backupPath).toBe(`${PATH}${LAUNCH_BACKUP_SUFFIX}1`);
    expect(fs.files[`${PATH}${LAUNCH_BACKUP_SUFFIX}`]).toBe('v1');
    expect(fs.files[`${PATH}${LAUNCH_BACKUP_SUFFIX}1`]).toBe('v2');
  });
});

describe('launchConfig - pickBackupPath', () => {
  let fs: ReturnType<typeof makeFs>;
  beforeEach(() => {
    fs = makeFs();
  });

  it('uses the plain suffix when it is free', async () => {
    expect(await pickBackupPath(PATH, fs)).toBe(`${PATH}${LAUNCH_BACKUP_SUFFIX}`);
  });

  it('walks to the first free numbered suffix', async () => {
    fs.files[`${PATH}${LAUNCH_BACKUP_SUFFIX}`] = 'a';
    fs.files[`${PATH}${LAUNCH_BACKUP_SUFFIX}1`] = 'b';
    expect(await pickBackupPath(PATH, fs)).toBe(`${PATH}${LAUNCH_BACKUP_SUFFIX}2`);
  });
});
