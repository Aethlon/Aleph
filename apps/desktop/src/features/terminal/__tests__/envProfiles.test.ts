// Per-task environment and command profiles.
//
// The model has three jobs and each has a way of going wrong that only a test
// catches: a profile whose environment is passed as a command PREFIX leaks into
// child processes differently than one applied to the shell; a `cwd` that
// escapes the project root (`../../..`) starts a task somewhere the user never
// asked for; and a stored list that round-trips a duplicate id makes "edit this
// profile" edit the wrong row.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import {
  MARKER_FILES,
  MAX_PROFILES_PER_PROJECT,
  VALIDATORS,
  blankEnvProfile,
  clearEnvProfiles,
  coerceEnvProfile,
  coerceEnvProfiles,
  defaultEnvProfilesFor,
  envProfileToArray,
  hasStoredEnvProfiles,
  loadEnvProfiles,
  normalizeEnvEntries,
  normalizeSubdir,
  profileCwd,
  removeEnvProfile,
  saveEnvProfiles,
  seedEnvProfilesIfAbsent,
  upsertEnvProfile,
  validatorSeed,
  type TaskEnvProfile,
} from '../envProfiles';

const profile = (over: Partial<TaskEnvProfile> = {}): TaskEnvProfile => ({
  id: 'p1',
  name: 'Rust — cargo check',
  validator: 'cargo',
  command: 'cargo check',
  env: [],
  subdir: '',
  ...over,
});

beforeEach(() => {
  localStorage.clear();
});

describe('normalizeEnvEntries', () => {
  it('parses KEY=VALUE text, keeping the value verbatim', () => {
    expect(normalizeEnvEntries('RUST_LOG=debug\nNODE_ENV=test')).toEqual([
      { key: 'NODE_ENV', value: 'test' },
      { key: 'RUST_LOG', value: 'debug' },
    ]);
  });

  it('keeps a value that contains "=" - only the first one separates', () => {
    expect(normalizeEnvEntries('ARGS=a=b=c')).toEqual([{ key: 'ARGS', value: 'a=b=c' }]);
  });

  it('keeps an empty value, which is a real (cleared) variable', () => {
    expect(normalizeEnvEntries('EMPTY=')).toEqual([{ key: 'EMPTY', value: '' }]);
  });

  it('drops an entry with no "=" rather than inventing a value', () => {
    expect(normalizeEnvEntries('JUST_A_FLAG')).toEqual([]);
    expect(normalizeEnvEntries('=novalue')).toEqual([]);
  });

  it('drops keys that are not environment variable names', () => {
    expect(normalizeEnvEntries('1BAD=x\nlower ok=yes\nwith-dash=x')).toEqual([]);
    expect(normalizeEnvEntries('_UNDERSCORE=1\nMIXED_case9=2')).toEqual([
      { key: '_UNDERSCORE', value: '1' },
      { key: 'MIXED_case9', value: '2' },
    ]);
  });

  it('accepts arrays, objects and {key,value} rows, and sorts by key', () => {
    expect(normalizeEnvEntries(['B=2', 'A=1'])).toEqual([
      { key: 'A', value: '1' },
      { key: 'B', value: '2' },
    ]);
    expect(normalizeEnvEntries({ Z: 'z', A: 'a' })).toEqual([
      { key: 'A', value: 'a' },
      { key: 'Z', value: 'z' },
    ]);
    expect(normalizeEnvEntries([{ key: 'C', value: 'c' }])).toEqual([{ key: 'C', value: 'c' }]);
  });

  it('lets the last write win on a duplicate key', () => {
    expect(normalizeEnvEntries('PATH_LIKE=x\nPATH_LIKE=y')).toEqual([{ key: 'PATH_LIKE', value: 'y' }]);
  });
});

describe('normalizeSubdir', () => {
  it('cleans separators, leading slashes and "." hops', () => {
    expect(normalizeSubdir('/backend/')).toBe('backend');
    expect(normalizeSubdir('backend\\crates')).toBe('backend/crates');
    expect(normalizeSubdir('./backend')).toBe('backend');
    expect(normalizeSubdir('  ')).toBe('');
    expect(normalizeSubdir(undefined)).toBe('');
  });

  it('refuses to climb above the project root', () => {
    // The single most important case: a profile must not be able to start a
    // task in a directory outside the project the user is in.
    expect(normalizeSubdir('../..')).toBe('');
    expect(normalizeSubdir('a/../../b')).toBe('b');
    expect(normalizeSubdir('../../etc')).toBe('etc');
  });
});

describe('profileCwd', () => {
  it('is the project root when there is no subdirectory', () => {
    expect(profileCwd(profile(), 'C:/dev/haru')).toBe('C:/dev/haru');
  });

  it('appends a normalised subdirectory', () => {
    expect(profileCwd(profile({ subdir: '/backend/crates/' }), 'C:/dev/haru')).toBe(
      'C:/dev/haru/backend/crates',
    );
  });

  it('does not double the separator when the root has a trailing one', () => {
    expect(profileCwd(profile({ subdir: 'backend' }), 'C:/dev/haru/')).toBe('C:/dev/haru/backend');
  });

  it('cannot escape the root', () => {
    expect(profileCwd(profile({ subdir: '../../windows' }), 'C:/dev/haru')).toBe('C:/dev/haru/windows');
  });
});

describe('coerceEnvProfile', () => {
  it('rejects a profile with no command - it would open a shell and do nothing', () => {
    expect(coerceEnvProfile({ id: 'p', command: '   ' })).toBeNull();
    expect(coerceEnvProfile({ id: 'p' })).toBeNull();
    expect(coerceEnvProfile(null)).toBeNull();
  });

  it('trims and defaults the fields a sloppy value would break', () => {
    const coerced = coerceEnvProfile({ id: 'p1', name: '  check  ', command: '  cargo check  ' });
    expect(coerced).toEqual({
      id: 'p1',
      name: 'check',
      command: 'cargo check',
      validator: null,
      env: [],
      subdir: '',
    });
  });

  it('falls back to the command when there is no name', () => {
    expect(coerceEnvProfile({ id: 'p', command: 'pytest -q' })?.name).toBe('pytest -q');
  });

  it('drops a validator id the backend does not have', () => {
    expect(coerceEnvProfile({ id: 'p', command: 'x', validator: 'gradle' })?.validator).toBeNull();
    expect(coerceEnvProfile({ id: 'p', command: 'x', validator: 'pytest' })?.validator).toBe('pytest');
  });

  it('mints an id when one is missing rather than rejecting the profile', () => {
    expect(coerceEnvProfile({ command: 'cargo check' })?.id).toBeTruthy();
  });
});

describe('coerceEnvProfiles', () => {
  it('drops unusable rows and duplicate ids, and clamps to the cap', () => {
    const many = Array.from({ length: MAX_PROFILES_PER_PROJECT + 10 }, (_, i) => ({
      id: `p${i}`,
      name: `n${i}`,
      command: `c${i}`,
    }));
    const out = coerceEnvProfiles([...many, { id: 'p0', name: 'dupe', command: 'x' }, { id: 'bad' }]);
    expect(out).toHaveLength(MAX_PROFILES_PER_PROJECT);
    // The first `p0` wins, so a duplicate cannot shadow a profile's settings.
    expect(out[0].name).toBe('n0');
  });

  it('returns empty for anything that is not a list', () => {
    expect(coerceEnvProfiles(null)).toEqual([]);
    expect(coerceEnvProfiles({ profiles: [] })).toEqual([]);
  });
});

describe('validator seeds', () => {
  it('mirrors the commands backend/src/validator runs, without the JSON flags', () => {
    const byId = Object.fromEntries(VALIDATORS.map((v) => [v.id, v]));
    // The JSON reporters exist so the backend can parse the output; a pane a
    // human watches must not get them.
    expect(byId.cargo.command).toBe('cargo check');
    expect(byId.cargo.command).not.toContain('--message-format');
    expect(byId.pytest.command).toBe('pytest -q');
    expect(byId.vitest.command).toBe('npx vitest run');
    expect(byId.vitest.command).not.toContain('--reporter');
    expect(byId.vitest.fallbackCommand).toBe('npm test -- --watch=false');
    expect(byId.tsc.command).toBe('npx tsc --noEmit');
    expect(byId.eslint.command).toBe('npx eslint .');
    expect(byId.eslint.command).not.toContain('--format');
  });

  it('covers exactly the five validators the backend has', () => {
    expect(VALIDATORS.map((v) => v.id).sort()).toEqual(['cargo', 'eslint', 'pytest', 'tsc', 'vitest']);
  });

  it('exposes a seed by id and null for a hand-written profile', () => {
    expect(validatorSeed('cargo')?.command).toBe('cargo check');
    expect(validatorSeed(null)).toBeNull();
    expect(validatorSeed('gradle' as never)).toBeNull();
  });
});

describe('defaultEnvProfilesFor', () => {
  const has = (...names: string[]) => ({ hasFile: (name: string) => names.includes(name) });

  it('seeds only the tools the project actually has', () => {
    const profiles = defaultEnvProfilesFor(has('Cargo.toml'));
    expect(profiles.map((p) => p.validator)).toEqual(['cargo']);
  });

  it('seeds both halves of a polyglot project', () => {
    const profiles = defaultEnvProfilesFor(has('Cargo.toml', 'package.json'));
    // `package.json` is the marker for vitest, tsc AND eslint, so all three
    // come with it - a Node project genuinely has all three tools.
    expect(profiles.map((p) => p.validator).sort()).toEqual(['cargo', 'eslint', 'tsc', 'vitest']);
  });

  it('does not invent a pytest profile for a Rust workspace', () => {
    expect(defaultEnvProfilesFor(has('Cargo.toml', 'package.json', 'requirements.txt')).map((p) => p.validator))
      .toContain('pytest');
    expect(defaultEnvProfilesFor(has('Cargo.toml')).map((p) => p.validator)).not.toContain('pytest');
  });

  it('is empty for a directory with nothing in it', () => {
    expect(defaultEnvProfilesFor(has())).toEqual([]);
  });

  it('gives every seed a stable id and the seed environment', () => {
    const profiles = defaultEnvProfilesFor(has('package.json'));
    const vitest = profiles.find((p) => p.validator === 'vitest');
    expect(vitest?.id).toBe('validator:vitest');
    expect(vitest?.env).toEqual([{ key: 'NODE_ENV', value: 'test' }]);
  });
});

describe('seedEnvProfilesIfAbsent', () => {
  /** A probe that answers only for the named files, and records what it was asked. */
  const probeFor = (...present: string[]) => {
    const asked: string[] = [];
    const probe = async (absolutePath: string) => {
      asked.push(absolutePath);
      return present.some((name) => absolutePath.endsWith(`/${name}`));
    };
    return { probe, asked };
  };

  it('seeds the tools the project really has, and STORES them', async () => {
    // The regression: the dock used to pass `hasFile: () => false`, which makes
    // every seed skip itself, so the palette's "Run a task" rows could never
    // appear. Storing matters too - the run path re-reads the list from storage.
    const { probe, asked } = probeFor('Cargo.toml');
    const profiles = await seedEnvProfilesIfAbsent('C:/dev/haru', probe);
    expect(profiles.map((p) => p.validator)).toEqual(['cargo']);
    expect(loadEnvProfiles('C:/dev/haru').map((p) => p.id)).toEqual(['validator:cargo']);
    // Asked about absolute paths, not bare names - `fs_exists` needs a path.
    expect(asked).toContain('C:/dev/haru/Cargo.toml');
    expect(asked.every((p) => p.startsWith('C:/dev/haru/'))).toBe(true);
  });

  it('probes every marker once, not once per seed that mentions it', async () => {
    const { probe, asked } = probeFor();
    await seedEnvProfilesIfAbsent('C:/dev/haru/', probe);
    // `package.json` is a marker for vitest, tsc and eslint - three seeds, one
    // existence check.
    expect(new Set(asked).size).toBe(asked.length);
    expect(asked.filter((p) => p.endsWith('/package.json'))).toHaveLength(1);
    expect(asked).toHaveLength(MARKER_FILES.length);
  });

  it('seeds a polyglot project from every tool it has', async () => {
    const { probe } = probeFor('Cargo.toml', 'package.json');
    const profiles = await seedEnvProfilesIfAbsent('C:/dev/haru', probe);
    expect(profiles.map((p) => p.validator).sort()).toEqual(['cargo', 'eslint', 'tsc', 'vitest']);
  });

  it('writes nothing when the project has no markers, so a later one still seeds', async () => {
    const { probe } = probeFor();
    expect(await seedEnvProfilesIfAbsent('C:/dev/haru', probe)).toEqual([]);
    expect(hasStoredEnvProfiles('C:/dev/haru')).toBe(false);
    expect(await seedEnvProfilesIfAbsent('C:/dev/haru', probeFor('Cargo.toml').probe)).toHaveLength(1);
  });

  it('never overwrites a stored list - an edited profile survives a reload', async () => {
    saveEnvProfiles('C:/dev/haru', [profile({ id: 'mine', command: 'cargo check --all-targets' })]);
    const { probe, asked } = probeFor('Cargo.toml');
    const profiles = await seedEnvProfilesIfAbsent('C:/dev/haru', probe);
    expect(profiles.map((p) => p.command)).toEqual(['cargo check --all-targets']);
    expect(asked).toEqual([]);
  });

  it('leaves a stored-but-corrupt list alone instead of silently re-seeding it', async () => {
    localStorage.setItem('haru:terminal-env-profiles:c:/dev/haru', '{not json');
    const { probe, asked } = probeFor('Cargo.toml');
    // `loadEnvProfiles` cannot tell this from "never stored" - both are `[]` -
    // so the seeding decision is made on the KEY, not on the loaded list.
    expect(await seedEnvProfilesIfAbsent('C:/dev/haru', probe)).toEqual([]);
    expect(asked).toEqual([]);
    expect(localStorage.getItem('haru:terminal-env-profiles:c:/dev/haru')).toBe('{not json');
  });

  it('survives a probe that rejects, and a missing project', async () => {
    const { probe } = probeFor();
    await expect(
      seedEnvProfilesIfAbsent('C:/dev/haru', async () => {
        throw new Error('fs_exists is not available');
      }),
    ).resolves.toEqual([]);
    expect(await seedEnvProfilesIfAbsent('', probe)).toEqual([]);
  });
});

describe('persistence, per project', () => {
  it('round-trips a list', () => {
    saveEnvProfiles('C:/dev/haru', [profile(), profile({ id: 'p2', command: 'pytest -q', validator: 'pytest' })]);
    const loaded = loadEnvProfiles('C:/dev/haru');
    expect(loaded).toHaveLength(2);
    expect(loaded[1].command).toBe('pytest -q');
  });

  it('keeps one project out of another’s list', () => {
    saveEnvProfiles('C:/dev/a', [profile({ id: 'a1' })]);
    saveEnvProfiles('C:/dev/b', [profile({ id: 'b1' })]);
    expect(loadEnvProfiles('C:/dev/a').map((p) => p.id)).toEqual(['a1']);
    expect(loadEnvProfiles('C:/dev/b').map((p) => p.id)).toEqual(['b1']);
  });

  it('normalises the project path so a slash style does not split the list', () => {
    saveEnvProfiles('C:\\Dev\\Haru', [profile({ id: 'x' })]);
    expect(loadEnvProfiles('C:/Dev/Haru').map((p) => p.id)).toEqual(['x']);
    expect(loadEnvProfiles('c:/dev/haru').map((p) => p.id)).toEqual(['x']);
  });

  it('is empty - never throwing - for missing, corrupt and absent keys', () => {
    expect(loadEnvProfiles('C:/dev/haru')).toEqual([]);
    localStorage.setItem('haru:terminal-env-profiles:c:/dev/haru', '{not json');
    expect(loadEnvProfiles('C:/dev/haru')).toEqual([]);
    localStorage.setItem('haru:terminal-env-profiles:c:/dev/haru', JSON.stringify({ profiles: [profile()] }));
    expect(loadEnvProfiles('C:/dev/haru')).toHaveLength(1);
    expect(loadEnvProfiles('')).toEqual([]);
  });

  it('survives a quota failure without losing the in-memory list', () => {
    const setItem = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('QuotaExceededError');
    });
    expect(() => saveEnvProfiles('C:/dev/haru', [profile()])).not.toThrow();
    setItem.mockRestore();
    expect(loadEnvProfiles('C:/dev/haru')).toEqual([]);
  });

  it('clear forgets the project', () => {
    saveEnvProfiles('C:/dev/haru', [profile()]);
    clearEnvProfiles('C:/dev/haru');
    expect(loadEnvProfiles('C:/dev/haru')).toEqual([]);
  });
});

describe('editing the list', () => {
  it('upsert replaces by id and appends a new one', () => {
    let list = [profile({ id: 'a', command: 'cargo check' })];
    list = upsertEnvProfile(list, profile({ id: 'a', command: 'cargo check --all-targets' }));
    expect(list).toHaveLength(1);
    expect(list[0].command).toBe('cargo check --all-targets');

    list = upsertEnvProfile(list, profile({ id: 'b', command: 'pytest -q' }));
    expect(list.map((p) => p.id)).toEqual(['a', 'b']);
  });

  it('upsert leaves the list alone when the new value is unusable', () => {
    const list = [profile({ id: 'a' })];
    expect(upsertEnvProfile(list, profile({ id: 'b', command: '' }))).toBe(list);
  });

  it('upsert is clamped to the cap', () => {
    let list: TaskEnvProfile[] = [];
    for (let i = 0; i < MAX_PROFILES_PER_PROJECT + 5; i++) {
      list = upsertEnvProfile(list, profile({ id: `p${i}` }));
    }
    expect(list).toHaveLength(MAX_PROFILES_PER_PROJECT);
  });

  it('remove drops by id and leaves an unknown id alone', () => {
    const list = [profile({ id: 'a' }), profile({ id: 'b' })];
    expect(removeEnvProfile(list, 'a').map((p) => p.id)).toEqual(['b']);
    expect(removeEnvProfile(list, 'zzz')).toEqual(list);
  });
});

describe('envProfileToArray', () => {
  it('is the KEY=VALUE form terminal_create takes, in stored order', () => {
    expect(
      envProfileToArray(profile({ env: [{ key: 'A', value: '1' }, { key: 'B', value: '2' }] })),
    ).toEqual(['A=1', 'B=2']);
  });

  it('is empty for a profile with no environment', () => {
    expect(envProfileToArray(profile())).toEqual([]);
  });
});

describe('blankEnvProfile', () => {
  it('is a unique, unsaved starting point', () => {
    const a = blankEnvProfile();
    const b = blankEnvProfile();
    expect(a.id).not.toBe(b.id);
    expect(a.command).toBe('');
    expect(a.validator).toBeNull();
  });
});

afterEach(() => {
  localStorage.clear();
});
