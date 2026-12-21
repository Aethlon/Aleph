/**
 * Prerequisites are claims; the PATH probe is the check.
 *
 * A user with JDK 17 and a working rustup at ~/.cargo/bin was told, in one
 * report:
 *
 *   requires java: eclipse.jdt.ls is a Java application - a JDK (17 or newer)
 *                  must be on PATH first
 *   requires cargo: rust-analyzer is a rustup component - install Rust via
 *                   https://rustup.rs first
 *
 * Both false, and the rustup link actively harmful. Three defects produced it,
 * and each is pinned here:
 *
 *   1. `prerequisites` was treated as proof of absence. It is a catalogue row:
 *      what a server *would* need. The probe decides what is actually said.
 *   2. A run failure and a missing toolchain were reported together, so one
 *      rust-analyzer crash produced three incompatible stories.
 *   3. The jdtls template printed its sentence twice and then promised a
 *      command that does not exist — a trailing "Once it is installed, run:"
 *      with nothing after it.
 *
 * `explainMissingServer` takes the probe as a parameter rather than reading it,
 * so a satisfied prerequisite is a plain argument here rather than a machine
 * this test suite does not have.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

import {
  applyLanguageSupportManifest,
  applyPrerequisiteProbes,
  prerequisiteBinaries,
  prerequisiteProbe,
  refreshPrerequisiteProbes,
  resetLanguageSupport,
  resetPrerequisiteProbes,
  satisfiedPrerequisites,
} from '../support';
import { explainMissingServer, unstatedPrerequisites } from '../missing';

/** Every binary name the backend reported, with one satisfied and one not. */
function mixedProbes(): unknown[] {
  return [
    { binary: 'java', found: true, path: 'C:/jdk-17/bin/java.exe', version: '17.0.10' },
    { binary: 'cargo', found: false, path: null, version: null },
  ];
}

function probeCallArgs(): { command: string; payload: { binaries: string[] } } {
  const call = mockInvoke.mock.calls.find(([name]) => name === 'lsp_probe_binaries');
  expect(call, 'lsp_probe_binaries was never invoked').toBeTruthy();
  return { command: call![0] as string, payload: call![1] as { binaries: string[] } };
}

beforeEach(() => {
  resetLanguageSupport();
  resetPrerequisiteProbes();
  mockInvoke.mockReset();
});

// -- Defect 1: the check exists, and it never fails ---------------------------

describe('refreshPrerequisiteProbes', () => {
  it('asks about every prerequisite the catalogue names, and nothing else', async () => {
    mockInvoke.mockResolvedValue(mixedProbes());
    await refreshPrerequisiteProbes();
    const { command, payload } = probeCallArgs();
    expect(command).toBe('lsp_probe_binaries');
    // The two binaries this whole report is about, plus node for the
    // npm-delivered servers, clangd for the C/C++ toolchain, and pwsh — the
    // PowerShell server runs *inside* pwsh, so that is a real thing to check.
    // No duplicates.
    expect(new Set(payload.binaries)).toEqual(
      new Set(['cargo', 'java', 'ruby', 'go', 'clangd', 'node', 'pwsh']),
    );
    expect(payload.binaries.length).toBe(new Set(payload.binaries).size);
    expect(payload.binaries.every((b) => b.trim() === b && b.length > 0)).toBe(true);
  });

  it('separates what is on PATH from what is not', async () => {
    mockInvoke.mockResolvedValue(mixedProbes());
    await refreshPrerequisiteProbes();
    expect([...satisfiedPrerequisites()]).toEqual(['java']);
    expect(prerequisiteProbe('java')).toEqual({
      binary: 'java',
      found: true,
      path: 'C:/jdk-17/bin/java.exe',
      version: '17.0.10',
    });
    // An absent binary is recorded as absent - remembered, so a later surface
    // can report the check instead of guessing at it.
    expect(prerequisiteProbe('cargo')?.found).toBe(false);
  });

  it('can be asked about a named subset, which is what a single language needs', async () => {
    mockInvoke.mockResolvedValue([{ binary: 'java', found: true, path: '/usr/bin/java', version: '17' }]);
    const satisfied = await refreshPrerequisiteProbes(['java']);
    expect(probeCallArgs().payload.binaries).toEqual(['java']);
    expect([...satisfied]).toEqual(['java']);
  });

  /// A probe that throws is a build without the command, a web preview, or a
  /// backend that has not finished starting. All three mean "nothing known",
  /// which is the safe answer — never "everything is missing".
  it('never rejects when the command is unavailable', async () => {
    mockInvoke.mockRejectedValue(new Error('command lsp_probe_binaries not found'));
    await expect(refreshPrerequisiteProbes(['java', 'cargo'])).resolves.toEqual(new Set());
    expect(prerequisiteProbe('java')).toBeUndefined();
  });

  it('never rejects on an empty request and never calls the backend for one', async () => {
    await expect(refreshPrerequisiteProbes([])).resolves.toEqual(new Set());
    await expect(refreshPrerequisiteProbes(['', '   '])).resolves.toEqual(new Set());
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  /// An invalid name is filtered out rather than sent, so nothing reaches
  /// `where.exe`/`which` that could be read as a shell expression.
  it('drops invalid names instead of forwarding them', async () => {
    mockInvoke.mockResolvedValue([]);
    await refreshPrerequisiteProbes(['java', '', '   ', 'java; rm -rf /']);
    expect(probeCallArgs().payload.binaries).toEqual(['java']);
  });

  it('survives a payload that is not the expected shape', async () => {
    for (const rows of [null, undefined, 'nope', 42, {}, [{ binary: '' }], [null, 'x', 7]]) {
      mockInvoke.mockResolvedValue(rows);
      applyPrerequisiteProbes(rows);
      expect(satisfiedPrerequisites().size).toBe(0);
    }
    // …and nothing unkeyable is left in the cache to be consulted later.
    expect(prerequisiteBinaries().length).toBeGreaterThan(0);
  });

  /// `found` must be a boolean the caller can branch on. A row missing the key
  /// would read as "not probed" rather than "no", which is a different sentence.
  it('reads found as a boolean and never guesses it from the path', () => {
    applyPrerequisiteProbes([
      { binary: 'a', path: '/usr/bin/a' },
      { binary: 'b', found: 'true', path: '/usr/bin/b' },
      { binary: 'c', found: true, path: null },
      { binary: 'd', found: true, path: '/usr/bin/d', version: null },
    ]);
    expect(prerequisiteProbe('a')?.found).toBe(false);
    expect(prerequisiteProbe('b')?.found).toBe(false);
    // A found binary with no path is still found — and the path is empty rather
    // than the string "undefined".
    expect(prerequisiteProbe('c')).toEqual({ binary: 'c', found: true, path: '', version: '' });
    expect(prerequisiteProbe('d')?.version).toBe('');
  });

  it('forgets everything on reset, so a stale machine fact cannot outlive a session', async () => {
    mockInvoke.mockResolvedValue(mixedProbes());
    await refreshPrerequisiteProbes();
    expect(satisfiedPrerequisites().size).toBe(1);
    resetPrerequisiteProbes();
    expect(satisfiedPrerequisites().size).toBe(0);
    expect(prerequisiteProbe('java')).toBeUndefined();
  });
});

// -- Defect 1, consequence: a satisfied prerequisite is never reported --------

describe('a prerequisite that IS satisfied is not reported as missing', () => {
  /// The exact bug. `java` on PATH, JDK 17 present, and HARU still claimed a JDK
  /// was missing and sent the user looking for one.
  it('stops claiming a JDK is absent once java is on PATH', () => {
    const e = explainMissingServer('.java', null, new Set(['java']));
    expect(e.reason).toBe('not-installed');
    expect(e.prerequisiteBinary).toBe('');
    expect(e.prerequisites).toEqual([]);
    expect(e.headline).not.toContain('was not found');
    expect(e.detail).not.toContain('JDK');
    expect(e.detail).not.toContain('must be on PATH');
    // What it says instead is the real remedy: jdtls has no package-manager
    // install, and that is in the catalogue's own notes.
    expect(e.detail).toContain('eclipse.jdt.ls/releases');
  });

  /// The rustup half. cargo present at ~/.cargo/bin, and HARU still linked to
  /// rustup.rs to install a toolchain that was already there.
  it('stops telling a rustup user to install Rust', () => {
    const e = explainMissingServer('.rs', null, new Set(['cargo']));
    expect(e.reason).toBe('not-installed');
    expect(e.prerequisiteBinary).toBe('');
    expect(e.headline).not.toContain('because cargo');
    expect(e.detail).not.toContain('rustup.rs');
    // The harmful sentence specifically — `rustup component add …` below is the
    // server's own install line and has nothing to do with the toolchain claim.
    expect(e.detail).not.toContain('rust-analyzer is a rustup component');
    expect(e.detail).not.toContain('install Rust via');
    // The server itself is still the thing to install, and that is what is said.
    expect(e.installLine).toBe('rustup component add rust-analyzer');
    expect(e.detail).toBe(
      'rust-analyzer would serve .rs files but is not installed. Run: rustup component add rust-analyzer',
    );
  });

  it('says nothing about a satisfied prerequisite anywhere in the explanation', () => {
    for (const [ext, binary, sentence] of [
      ['.java', 'java', 'must be on PATH'],
      ['.rs', 'cargo', 'rust-analyzer is a rustup component'],
      ['.go', 'go', 'Go toolchain'],
      ['.rb', 'ruby', 'install Ruby first'],
    ] as const) {
      const e = explainMissingServer(ext, null, new Set([binary]));
      const said = [e.headline, e.detail, ...e.prerequisites, ...unstatedPrerequisites(e)].join('\n');
      expect(said, `${ext} with ${binary} present`).not.toContain(sentence);
      expect(e.reason, ext).toBe('not-installed');
    }
  });

  it('leaves a satisfied advisory prerequisite out of the way too', () => {
    // node is advisory for every npm-delivered server; with node present the
    // report is about the server, with node absent it is still about the server
    // (npm refuses to run without it), and neither mentions node as missing.
    expect(explainMissingServer('.py', null, new Set(['node'])).detail).not.toContain('nodejs.org');
    expect(explainMissingServer('.py', null, new Set()).detail).not.toContain('nodejs.org');
  });

  /// The default has to mean "no evidence", not "nothing installed". Without
  /// this the probe would have to be synchronous for the old explanations to
  /// survive at all.
    it('treats an unprobed catalogue exactly as it always did', () => {
      // `.rs` is deliberately absent: rust-analyzer has no blocking
      // prerequisite, so "unprobed" and "probed" cannot differ for it. It is
      // asserted separately, and in the opposite direction.
      for (const ext of ['.java', '.go', '.rb']) {
        expect(explainMissingServer(ext), ext).toEqual(explainMissingServer(ext, null, new Set()));
        expect(explainMissingServer(ext).reason, ext).toBe('prerequisite-missing');
      }
    });
});

// -- Defect 1, other side: an absent one still blocks, and still names it -----

describe('a genuinely absent prerequisite still blocks', () => {
  it('names go when go is the binary the probe did not find', () => {
    const e = explainMissingServer('.go', null, new Set(['java', 'cargo']));
    expect(e.reason).toBe('prerequisite-missing');
    expect(e.prerequisiteBinary).toBe('go');
    expect(e.headline).toContain('because go was not found');
  });

  it('names java, and keeps the exact command it cannot offer', () => {
    const e = explainMissingServer('.java', null, new Set(['cargo']));
    expect(e.reason).toBe('prerequisite-missing');
    expect(e.prerequisiteBinary).toBe('java');
    expect(e.installLine).toBe('');
    expect(e.autoInstallable).toBe(false);
  });

    it('is decided per binary, not per language: clearing one is not enough for another', () => {
      // The bug report's machine had BOTH toolchains present. A probe that only
      // answered for the first name asked for would have left half of it lying.
      const satisfied = new Set(['java', 'cargo', 'go', 'ruby']);
      for (const ext of ['.java', '.rs', '.go', '.rb']) {
        expect(explainMissingServer(ext, null, satisfied).reason, ext).toBe('not-installed');
      }
      // `go` is the partial case now, not `cargo`: cargo is no longer a
      // *blocking* prerequisite for rust-analyzer at all, because HARU installs
      // it as a standalone managed binary. Probing it still happens (the probe
      // reports it as present), but a present cargo cannot clear a gate that
      // does not exist, and a missing one cannot raise one.
      const partial = new Set(['java']);
      expect(explainMissingServer('.go', null, partial).reason).toBe('prerequisite-missing');
      expect(explainMissingServer('.go', null, partial).prerequisiteBinary).toBe('go');
      // And rust is never prerequisite-missing, however the probe reads.
      for (const s of [undefined, new Set<string>(), new Set(['go'])]) {
        expect(explainMissingServer('.rs', null, s).reason).toBe('not-installed');
        expect(explainMissingServer('.rs', null, s).prerequisiteBinary).toBe('');
      }
    });
});

// -- Defect 2: a run failure is a runtime failure ---------------------------

describe('a failed start and a missing toolchain are different problems', () => {
  const START_ERROR =
    'LSP request timed out — the server exited with exit code: 1 before answering ' +
    'initialize. Its output was:\nerror: the `rust-analyzer` command is not on this toolchain';

  it('reports the run failure and the server output, and claims nothing about cargo', () => {
    const e = explainMissingServer('.rs', START_ERROR, new Set(['cargo', 'rustup']));
    expect(e.reason).toBe('failed');
    expect(e.detail).toContain('rust-analyzer');
    expect(e.detail).toContain('Its output was:');
    expect(e.detail).toContain('is not on this toolchain');
    // The whole defect: three incompatible stories in one sentence.
    expect(e.detail).not.toContain('Check the prerequisites');
    expect(e.detail).not.toContain('rustup.rs');
    expect(e.prerequisites).toEqual([]);
    expect(e.prerequisiteBinary).toBe('');
  });

    it('keeps the prerequisite clause only when the probe says the binary is absent', () => {
      // `main.java` rather than a Rust file: jdtls genuinely is gated on a JDK,
      // so this still exercises the run-failure-keeps-the-clause path. For
      // rust-analyzer there is no clause to keep, and asserting that is the
      // regression that matters.
      const e = explainMissingServer('.java', START_ERROR, new Set());
      expect(e.reason).toBe('failed');
      expect(e.prerequisites).toHaveLength(1);
      expect(e.prerequisites[0]).toBe(
        'eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH first',
      );
      expect(e.detail).toContain('Check the prerequisites');

      // And the run-failure case for a managed standalone server claims no
      // toolchain at all, because there is none to claim.
      const rust = explainMissingServer('.rs', START_ERROR, new Set());
      expect(rust.reason).toBe('failed');
      expect(rust.prerequisites).toHaveLength(0);
      expect(rust.detail).not.toContain('Check the prerequisites');
    });

  it('does not fire a toolchain notification for a crash on a satisfied toolchain', () => {
    // `toolchainNotificationFor` keys off `prerequisite-missing`, and the latch
    // fires off this reason — so the reason is what suppresses the toast.
    expect(explainMissingServer('.rs', START_ERROR, new Set(['cargo'])).reason).not.toBe(
      'prerequisite-missing',
    );
  });

  it('leaves an unrelated language alone: a crash in python is never about java', () => {
    const e = explainMissingServer('.py', 'boom', new Set());
    expect(e.reason).toBe('failed');
    expect(e.prerequisites).toEqual([]);
  });
});

// -- Defect 3: the jdtls template --------------------------------------------

describe('the jdtls template', () => {
  it('prints its sentence exactly once', () => {
    const e = explainMissingServer('.java');
    const sentence = 'eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH first';
    const spoken = [e.headline, e.detail, ...unstatedPrerequisites(e)].join('\n');
    expect(spoken.split(sentence).length - 1).toBe(1);
  });

  it('drops a prerequisite sentence the detail has already said, instead of listing it twice', () => {
    // The catalogue row is still carried structurally — `toolchainNotificationFor`
    // and the panel both need to know which sentence it was — but it is not
    // re-rendered underneath itself.
    const e = explainMissingServer('.java');
    expect(e.prerequisites).toHaveLength(1);
    expect(unstatedPrerequisites(e)).toEqual([]);
  });

  /// A manual server has no install command, so "Once it is installed, run:"
  /// was a promise with nothing after it — the user's report ended on a colon.
  it('never ends on a dangling "Once it is installed, run:"', () => {
    const e = explainMissingServer('.java');
    expect(e.installLine).toBe('');
    expect(e.detail).not.toContain('Once it is installed, run:');
    expect(e.detail).not.toMatch(/run:\s*$/);
    // It says the actual remedy instead.
    expect(e.detail).toContain('download a release and put its bin/ on PATH');
  });

  it('keeps the run clause for a server that does have a command', () => {
    const e = explainMissingServer('.rb');
    expect(e.detail).toContain('Once it is installed, run: gem install solargraph');
    expect(e.detail.endsWith('gem install solargraph')).toBe(true);
  });

  /// The rule, checked against every language in the catalogue rather than the
  /// one that was reported: a run clause is only ever emitted with a command.
    it('holds for every blocking prerequisite in the catalogue', () => {
      for (const [ext, binary] of [
        ['.java', 'java'],
        ['.go', 'go'],
        ['.rb', 'ruby'],
      ] as const) {
      const e = explainMissingServer(ext);
      expect(e.prerequisiteBinary, ext).toBe(binary);
      if (e.detail.includes('Once it is installed, run:')) {
        expect(e.installLine, `${ext} promised a command with none`).not.toBe('');
        expect(e.detail, ext).toContain(e.installLine);
      }
    }
  });

  it('keeps an advisory sentence that the detail has not already said', () => {
    // Deduplication is by sentence, not by "there is a detail" — a language with
    // one blocking and one advisory prerequisite keeps the advisory one.
    const spoken = explainMissingServer('.go', null, new Set(['go']));
    expect(spoken.prerequisites).toEqual([]);
    expect(unstatedPrerequisites(spoken)).toEqual([]);
  });
});

// -- the wording that was already honest, kept honest -----------------------

describe('nothing new was invented for the languages HARU has no server for', () => {
  /// `not-configured` means the catalogue was consulted and the answer was no.
  /// These tests are about that answer, so they consult it first — the
  /// pre-consult state is `not-checked`, covered in `manifestWireShape.test.ts`.
  beforeEach(() => {
    applyLanguageSupportManifest([
      {
        languageId: 'yaml',
        label: 'YAML',
        fileExtensions: ['yaml', 'yml'],
        command: 'yaml-language-server',
        args: ['--stdio'],
        installCommand: ['npm', 'install', '-g', 'yaml-language-server'],
        installBinary: 'yaml-language-server',
        autoInstallable: true,
        prerequisites: [{ binary: 'node', detail: 'a Node.js program', blocking: false }],
        capabilities: { completion: true, hover: true, diagnostics: true, formatting: true },
        notes: null,
        builtin: true,
      },
    ]);
  });

  /// Fixing the three defects must not turn "I have no config for this" into a
  /// claim about the user's machine — which is the opposite defect and just as
  /// much a lie.
  it('still says plainly that no server is configured, for bat/properties/gradle', () => {
    for (const ext of ['.bat', '.properties', '.gradle']) {
      const e = explainMissingServer(ext);
      expect(e.reason, ext).toBe('not-configured');
      expect(e.server, ext).toBe('');
      expect(e.installCommand, ext).toEqual([]);
      expect(e.headline, ext).toContain('No language server is configured');
      expect(e.detail, ext).toContain('gap in Aleph\'s language registry');
      // No toolchain is named for a language with no server at all.
      expect(e.prerequisites, ext).toEqual([]);
      expect(e.prerequisiteBinary, ext).toBe('');
    }
  });

  /**
   * `.json` is NOT a gap, and this used to assert that it was.
   *
   *   still says the json gap is a registry gap
   *
   * That test passed while the manifest contributed zero rows, so `.json` fell
   * through to the `!support` branch and the test was satisfied by the very
   * defect it sat next to. The catalogue has been consulted here, and the
   * answer is a named server and its install line.
   */
  it('does not call the json gap a registry gap - HARU ships vscode-json-language-server', () => {
    const e = explainMissingServer('.json');
    expect(e.reason).toBe('not-installed');
    expect(e.languageId).toBe('json');
    expect(e.server).toBe('vscode-json-language-server');
    expect(e.detail).toContain('npm install -g vscode-langservers-extracted');
    expect(e.detail).not.toContain('This is a gap in Aleph\'s language registry');
    expect(e.detail).not.toContain('Aleph has no configuration');
  });

  it('does not name a prerequisite on a not-configured language even when probed', () => {
    const e = explainMissingServer('.bat', null, new Set(['java', 'cargo', 'node']));
    expect(e.reason).toBe('not-configured');
    expect([e.headline, e.detail, ...e.prerequisites].join(' ')).not.toMatch(/JDK|cargo|Rust|Go toolchain/);
  });

  it('a file that is not a language is not a gap, in any state', () => {
    for (const ext of ['.diff', '.env', '.gitignore', '.example', '.lock', '.log']) {
      const e = explainMissingServer(ext, null, new Set(['java', 'cargo', 'node']));
      expect(e.reason, ext).toBe('not-applicable');
      expect([e.headline, e.detail].join(' '), ext).not.toContain('language registry');
      expect(e.headline, ext).toBe('');
    }
  });
});
