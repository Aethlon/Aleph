// Terminal link handling: what counts as a path, and where an activated link
// goes. Both halves are asserted against output shapes copied out of real
// toolchains (rustc/cargo, tsc, rg) rather than hand-written strings, because
// the failure mode this guards against - a slash in ordinary prose turning into
// a clickable link - only shows up against real text.
import { describe, it, expect, vi, afterEach } from 'vitest';
import type { ILink, ILinkHandler, ILinkProvider, Terminal } from 'xterm';
import {
  FILE_LOCATION_PATTERN,
  activateTerminalLink,
  createFileLinkProvider,
  createModifierCursor,
  createOscLinkHandler,
  createWebLinkHandler,
  fileUriToPath,
  findFileLocations,
  installTerminalLinks,
  isHttpUrl,
  looksLikeFilePath,
  openExternalUrl,
  parseFileLocation,
  resolveLinkPath,
  shouldActivateLink,
  watchModifierKeys,
  type TerminalLinkDeps,
} from '../terminalLinks';

const flush = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

/** A mouse event with only the modifiers the guard reads. */
function mouse(overrides: { ctrlKey?: boolean; metaKey?: boolean } = {}): MouseEvent {
  return {
    ctrlKey: false,
    metaKey: false,
    ...overrides,
  } as unknown as MouseEvent;
}

function makeDeps(overrides: Partial<TerminalLinkDeps> = {}): TerminalLinkDeps {
  return {
    openFile: vi.fn(() => Promise.resolve()),
    cwd: () => '/home/u/haru',
    openExternal: vi.fn(() => Promise.resolve()),
    onError: vi.fn(),
    ...overrides,
  };
}

/** A terminal that is only as real as the provider needs: one line of text. */
function makeTerminal(lines: string[]) {
  const providers: ILinkProvider[] = [];
  let disposed = 0;
  const term = {
    element: null,
    options: { linkHandler: null as ILinkHandler | null },
    buffer: {
      active: {
        // xterm's buffer is 0-based, exactly like the array behind it.
        getLine: (y: number) => {
          const text = lines[y];
          return text === undefined ? undefined : { translateToString: () => text };
        },
      },
    },
    registerLinkProvider: (provider: ILinkProvider) => {
      providers.push(provider);
      return {
        dispose: () => {
          disposed += 1;
        },
      };
    },
  } as unknown as Terminal;
  return { term, providers, disposedCount: () => disposed };
}

function provideLinks(provider: ILinkProvider, y: number): ILink[] {
  let links: ILink[] | undefined;
  provider.provideLinks(y, (result) => {
    links = result;
  });
  return links ?? [];
}

let openSpy: ReturnType<typeof vi.spyOn> | undefined;

afterEach(() => {
  openSpy?.mockRestore();
  openSpy = undefined;
});

/** `window.open` is the failure this whole module exists to prevent. */
function watchWindowOpen() {
  openSpy = vi.spyOn(window, 'open').mockReturnValue(null);
  return openSpy;
}

// -- the shapes real toolchains print ---------------------------------------

/** `cargo check` + rustc: a Windows drive path, indented under the arrow. */
const RUSTC_WINDOWS = '  --> C:\\src\\main.rs:10:3';
/** rustc: a POSIX relative path with a column. */
const RUSTC_POSIX = '  --> backend/src/world.rs:88:41';
/** rustc thread notes and panic backtraces use the same bare shape. */
const PANIC_FRAME = '   17:      std::panicking::begin_panic_handler src/lib.rs:882:31';
/** `tsc --noEmit`: `file(line,col)`, not `file:line:col`. */
const TSC_OUTPUT = "src/app.ts(12,5): error TS2345: Argument of type 'number' is not assignable to parameter of type 'string'.";
/** `rg --column`: `file:line:col:text`. */
const RG_OUTPUT = 'frontend/src/store/index.ts:210:1:  currentDir: state.currentDir,';
/** `rg -n`: `file:line:text`. */
const RG_PLAIN = 'backend/src/main.rs:120:    foo();';
/** eslint's compact machine format. */
const ESLINT_OUTPUT = '/home/u/haru/src/app.js:12:5: Unexpected console statement';

const PROSE = [
  'and/or is not a path',
  'error: could not compile `haru` (lib) due to 1 previous error',
  'error: cannot find module \'serde/json\'',
  'warning: `haru` (lib) generated 3 warnings',
  '   Compiling haru v0.1.0 (/home/u/haru)',
  '    Downloading crates ...',
  '    Finished dev [unoptimized + debuginfo] target(s) in 12.34s',
  '12:30:45 build finished',
  'main:10 is a label, not a file',
  'ratio 3:4 of the build',
];

describe('file location matching - real toolchain output', () => {
  it('matches a rustc location on a Windows drive path', () => {
    expect(findFileLocations(RUSTC_WINDOWS)).toEqual([
      {
        path: 'C:\\src\\main.rs',
        line: 10,
        column: 3,
        index: 6,
        text: 'C:\\src\\main.rs:10:3',
      },
    ]);
  });

  it('matches a rustc location on a relative POSIX path', () => {
    expect(findFileLocations(RUSTC_POSIX)).toEqual([
      {
        path: 'backend/src/world.rs',
        line: 88,
        column: 41,
        index: 6,
        text: 'backend/src/world.rs:88:41',
      },
    ]);
  });

  it("keeps rustc's `at src/lib.rs:882:31` note intact", () => {
    expect(findFileLocations(PANIC_FRAME)).toEqual([
      {
        path: 'src/lib.rs',
        line: 882,
        column: 31,
        index: 48,
        text: 'src/lib.rs:882:31',
      },
    ]);
  });

  it("matches tsc's file(line,col) shape", () => {
    expect(findFileLocations(TSC_OUTPUT)).toEqual([
      { path: 'src/app.ts', line: 12, column: 5, index: 0, text: 'src/app.ts(12,5)' },
    ]);
  });

  it('matches every location on an rg --column line', () => {
    expect(findFileLocations(RG_OUTPUT)).toEqual([
      {
        path: 'frontend/src/store/index.ts',
        line: 210,
        column: 1,
        index: 0,
        text: 'frontend/src/store/index.ts:210:1',
      },
    ]);
  });

  it('matches an rg line that has no column', () => {
    expect(findFileLocations(RG_PLAIN)).toEqual([
      {
        path: 'backend/src/main.rs',
        line: 120,
        column: null,
        index: 0,
        text: 'backend/src/main.rs:120',
      },
    ]);
  });

  it('matches an absolute eslint location', () => {
    expect(findFileLocations(ESLINT_OUTPUT)).toEqual([
      {
        path: '/home/u/haru/src/app.js',
        line: 12,
        column: 5,
        index: 0,
        text: '/home/u/haru/src/app.js:12:5',
      },
    ]);
  });

  it('finds two locations on one line, with their own offsets', () => {
    expect(findFileLocations('  --> src/a.rs:4:5 and --> src/b.rs:9')).toEqual([
      { path: 'src/a.rs', line: 4, column: 5, index: 6, text: 'src/a.rs:4:5' },
      { path: 'src/b.rs', line: 9, column: null, index: 27, text: 'src/b.rs:9' },
    ]);
  });

  it.each(PROSE)('treats prose as prose: %s', (line) => {
    expect(findFileLocations(line)).toEqual([]);
  });
});

describe('what counts as a path', () => {
  it.each([
    'C:\\src\\main.rs',
    'C:/src/main.rs',
    '/home/u/haru/src/main.rs',
    './src/main.rs',
    '../lib/util.rs',
    'src/features/terminal/terminalLinks.ts',
    'file.rs',
    'Cargo.toml',
  ])('accepts %s', (path) => {
    expect(looksLikeFilePath(path)).toBe(true);
  });

  it.each([
    'http://localhost:3000',
    'file:///home/u/main.rs',
    'https://xtermjs.org/docs',
    'main',
    '12',
    'and/or',
    'README',
  ])('rejects %s', (path) => {
    expect(looksLikeFilePath(path)).toBe(false);
  });

  it('rejects a bare name with no extension - VS Code makes the same trade', () => {
    expect(parseFileLocation('main:10')).toBeNull();
  });

  it('rejects a clock reading', () => {
    expect(parseFileLocation('12:30:45')).toBeNull();
  });

  it('rejects an ssh target', () => {
    expect(parseFileLocation('192.168.0.1:22')).toBeNull();
  });
});

describe('paths vs URLs', () => {
  it('leaves a bare URL to the web-link provider', () => {
    const url = 'https://xtermjs.org/docs/api/terminal/classes/terminal.html';
    expect(findFileLocations(`Docs: ${url}`)).toEqual([]);
    expect(isHttpUrl(url)).toBe(true);
  });

  it('leaves a URL with a port to the web-link provider', () => {
    expect(findFileLocations('Dev server on http://localhost:3000/app:1 is up')).toEqual([]);
    expect(isHttpUrl('http://localhost:3000')).toBe(true);
  });

  it('only trusts http and https', () => {
    expect(isHttpUrl('mailto:someone@example.com')).toBe(false);
    expect(isHttpUrl('javascript:alert(1)')).toBe(false);
    expect(isHttpUrl('vscode://file/main.rs')).toBe(false);
  });

  it('leaves a version-like number alone', () => {
    expect(findFileLocations('serde 1.0.210:2 resolved')).toEqual([]);
  });
});

describe('the file provider', () => {
  it('links the location and skips the rest of the line', () => {
    const { term } = makeTerminal(['error: boom', RUSTC_POSIX]);
    const links = provideLinks(createFileLinkProvider(term, makeDeps()), 2);
    expect(links).toHaveLength(1);
    expect(links[0].text).toBe('backend/src/world.rs:88:41');
    // Ranges are 1-based and inclusive on both ends.
    expect(links[0].range).toEqual({ start: { x: 7, y: 2 }, end: { x: 32, y: 2 } });
    expect(links[0].decorations).toEqual({ pointerCursor: false, underline: true });
  });

  it('returns undefined for a line with no location', () => {
    const { term } = makeTerminal([PROSE[0]]);
    let result: ILink[] | undefined = [];
    createFileLinkProvider(term, makeDeps()).provideLinks(1, (links) => {
      result = links;
    });
    expect(result).toBeUndefined();
  });

  it('reports no links for a line the buffer does not have', () => {
    const { term } = makeTerminal([]);
    expect(provideLinks(createFileLinkProvider(term, makeDeps()), 9)).toEqual([]);
  });

  it('ctrl-click opens the file in the editor at that line and column', async () => {
    const deps = makeDeps();
    const opened = vi.fn();
    window.addEventListener('haru:goto-line', opened, { once: true });
    const { term } = makeTerminal([RUSTC_POSIX]);
    const link = provideLinks(createFileLinkProvider(term, deps), 1)[0];

    link.activate(mouse({ ctrlKey: true }), link.text);
    await flush();

    expect(deps.openFile).toHaveBeenCalledWith('/home/u/haru/backend/src/world.rs');
    const detail = (opened.mock.calls[0][0] as CustomEvent).detail;
    expect(detail).toEqual({
      path: '/home/u/haru/backend/src/world.rs',
      line: 88,
      column: 41,
    });
    expect(watchWindowOpen()).not.toHaveBeenCalled();
  });

  it('meta-click works too, so macOS users are not left out', async () => {
    const deps = makeDeps();
    const { term } = makeTerminal(['  src/main.rs:4:5']);
    const link = provideLinks(createFileLinkProvider(term, deps), 1)[0];
    link.activate(mouse({ metaKey: true }), link.text);
    await flush();
    expect(deps.openFile).toHaveBeenCalledWith('/home/u/haru/src/main.rs');
  });

  it('resolves a relative path against the terminal cwd', async () => {
    const deps = makeDeps({ cwd: () => 'C:\\src\\haru' });
    const { term } = makeTerminal(['  file.rs:10']);
    const link = provideLinks(createFileLinkProvider(term, deps), 1)[0];
    link.activate(mouse({ ctrlKey: true }), link.text);
    await flush();
    expect(deps.openFile).toHaveBeenCalledWith('C:\\src\\haru\\file.rs');
  });

  it('a plain click does nothing, so selecting the line survives', () => {
    const deps = makeDeps();
    const { term } = makeTerminal([RUSTC_POSIX]);
    const link = provideLinks(createFileLinkProvider(term, deps), 1)[0];
    link.activate(mouse(), link.text);
    expect(deps.openFile).not.toHaveBeenCalled();
  });
});

describe('the modifier gate', () => {
  it('requires ctrl or meta', () => {
    expect(shouldActivateLink({})).toBe(false);
    expect(shouldActivateLink({ ctrlKey: false, metaKey: false })).toBe(false);
    expect(shouldActivateLink({ ctrlKey: true })).toBe(true);
    expect(shouldActivateLink({ metaKey: true })).toBe(true);
  });

  it('only points the cursor while the modifier is held', () => {
    const cursor = createModifierCursor();
    const link: ILink = {
      text: 'src/main.rs:4',
      range: { start: { x: 1, y: 1 }, end: { x: 12, y: 1 } },
      activate: () => {},
      decorations: { pointerCursor: false, underline: true },
    };
    cursor.hover(link, false);
    expect(link.decorations?.pointerCursor).toBe(false);
    cursor.modifierChanged(true);
    expect(link.decorations?.pointerCursor).toBe(true);
    cursor.modifierChanged(false);
    expect(link.decorations?.pointerCursor).toBe(false);
  });

  it('flips the cursor from a keypress, with no mouse movement', () => {
    const target = document.createElement('div');
    const cursor = createModifierCursor();
    const link: ILink = {
      text: 'src/main.rs:4',
      range: { start: { x: 1, y: 1 }, end: { x: 12, y: 1 } },
      activate: () => {},
      decorations: { pointerCursor: false, underline: true },
    };
    cursor.hover(link, false);
    const unwatch = watchModifierKeys(target, cursor);
    target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control' }));
    expect(link.decorations?.pointerCursor).toBe(true);
    target.dispatchEvent(new KeyboardEvent('keyup', { key: 'Control' }));
    expect(link.decorations?.pointerCursor).toBe(false);
    unwatch();
    target.dispatchEvent(new KeyboardEvent('keydown', { key: 'Control' }));
    expect(link.decorations?.pointerCursor).toBe(false);
  });

  it('survives a terminal with no element to watch', () => {
    expect(() => watchModifierKeys(null, createModifierCursor())()).not.toThrow();
  });
});

describe('the web-link handler', () => {
  it('sends an http link to the system browser, never window.open', () => {
    const deps = makeDeps();
    const spy = watchWindowOpen();
    createWebLinkHandler(deps)(mouse(), 'https://xtermjs.org/docs');
    expect(deps.openExternal).toHaveBeenCalledWith('https://xtermjs.org/docs');
    expect(spy).not.toHaveBeenCalled();
  });

  it('drops a scheme the OS browser was never asked to open', () => {
    const deps = makeDeps();
    const spy = watchWindowOpen();
    createWebLinkHandler(deps)(mouse(), 'javascript:alert(document.cookie)');
    createWebLinkHandler(deps)(mouse(), 'file:///etc/passwd');
    expect(deps.openExternal).not.toHaveBeenCalled();
    expect(spy).not.toHaveBeenCalled();
  });

  it('reports an opener failure instead of swallowing it', async () => {
    const onError = vi.fn();
    const deps = makeDeps({
      openExternal: vi.fn(() => Promise.reject(new Error('no handler'))),
      onError,
    });
    openExternalUrl('https://example.com', deps);
    await flush();
    expect(onError).toHaveBeenCalledWith('Could not open https://example.com');
  });
});

describe('OSC 8 links', () => {
  it('opens a file URI in the editor, modifier held', async () => {
    const deps = makeDeps();
    const handler = createOscLinkHandler(deps);
    handler.activate(mouse({ ctrlKey: true }), 'file:///home/u/haru/src/main.rs', {
      start: { x: 1, y: 1 },
      end: { x: 10, y: 1 },
    });
    await flush();
    expect(deps.openFile).toHaveBeenCalledWith('/home/u/haru/src/main.rs');
    expect(watchWindowOpen()).not.toHaveBeenCalled();
  });

  it('needs the modifier for a file URI, so a plain click cannot hijack a tab', () => {
    const deps = makeDeps();
    createOscLinkHandler(deps).activate(mouse(), 'file:///home/u/haru/src/main.rs', {
      start: { x: 1, y: 1 },
      end: { x: 10, y: 1 },
    });
    expect(deps.openFile).not.toHaveBeenCalled();
  });

  it('treats an http URI like any other URL: plain click, system browser', () => {
    const deps = makeDeps();
    const spy = watchWindowOpen();
    createOscLinkHandler(deps).activate(mouse(), 'https://example.com', {
      start: { x: 1, y: 1 },
      end: { x: 10, y: 1 },
    });
    expect(deps.openExternal).toHaveBeenCalledWith('https://example.com');
    expect(spy).not.toHaveBeenCalled();
  });

  it('drops a javascript: OSC 8 link, modifier or not', () => {
    const deps = makeDeps();
    const spy = watchWindowOpen();
    createOscLinkHandler(deps).activate(
      mouse({ ctrlKey: true }),
      'javascript:alert(1)',
      { start: { x: 1, y: 1 }, end: { x: 10, y: 1 } },
    );
    expect(deps.openExternal).not.toHaveBeenCalled();
    expect(spy).not.toHaveBeenCalled();
  });

  it('asks xterm for non-http protocols, and re-checks the scheme itself', () => {
    expect(createOscLinkHandler(makeDeps()).allowNonHttpProtocols).toBe(true);
    // The reach is only useful because activateTerminalLink validates it.
    const deps = makeDeps();
    activateTerminalLink('file:///C:/src/main.rs', deps);
    expect(deps.openFile).toHaveBeenCalledWith('C:/src/main.rs');
    expect(deps.openExternal).not.toHaveBeenCalled();
  });
});

describe('installTerminalLinks', () => {
  it('registers the path provider and takes over the OSC 8 handler', () => {
    const { term, providers } = makeTerminal([RUSTC_WINDOWS]);
    const previous: ILinkHandler = { activate: () => {}, hover: () => {}, leave: () => {} };
    term.options.linkHandler = previous;
    const installed = installTerminalLinks(term, makeDeps());

    expect(providers).toHaveLength(1);
    expect(provideLinks(providers[0], 1)[0].text).toBe('C:\\src\\main.rs:10:3');
    expect(term.options.linkHandler).not.toBe(previous);
    expect(typeof term.options.linkHandler?.activate).toBe('function');

    installed.dispose();
    expect(term.options.linkHandler).toBe(previous);
  });

  it('restores a terminal that had no handler at all', () => {
    const { term, disposedCount } = makeTerminal([RUSTC_WINDOWS]);
    const installed = installTerminalLinks(term, makeDeps());
    expect(term.options.linkHandler).not.toBeNull();
    installed.dispose();
    expect(term.options.linkHandler).toBeNull();
    expect(disposedCount()).toBe(1);
  });
});

describe('path resolution', () => {
  it('leaves absolute paths alone', () => {
    expect(resolveLinkPath('/home/u/a.rs', '/home/u/haru')).toBe('/home/u/a.rs');
    expect(resolveLinkPath('C:\\src\\a.rs', 'C:\\src\\haru')).toBe('C:\\src\\a.rs');
  });

  it('joins relative paths onto the cwd, POSIX and Windows', () => {
    expect(resolveLinkPath('src/a.rs', '/home/u/haru/')).toBe('/home/u/haru/src/a.rs');
    expect(resolveLinkPath('./src/a.rs', '/home/u/haru')).toBe('/home/u/haru/src/a.rs');
    expect(resolveLinkPath('../lib/a.rs', '/home/u/haru/src')).toBe('/home/u/haru/src/../lib/a.rs');
    expect(resolveLinkPath('src/a.rs', 'C:\\src\\haru')).toBe('C:\\src\\haru\\src\\a.rs');
  });

  it('gives up cleanly when the shell never reported a cwd', () => {
    expect(resolveLinkPath('src/a.rs', '  ')).toBe('src/a.rs');
  });

  it('decodes a file URI, Windows drive and all', () => {
    expect(fileUriToPath('file:///C:/src/main.rs')).toBe('C:/src/main.rs');
    expect(fileUriToPath('file:///home/u/a%20b.rs')).toBe('/home/u/a b.rs');
    expect(fileUriToPath('https://example.com/a.rs')).toBeNull();
  });
});

describe('the exported pattern', () => {
  it('is a global regex, so a scan never leaks its position', () => {
    expect(FILE_LOCATION_PATTERN.flags).toContain('g');
    expect(findFileLocations(RG_PLAIN)).toHaveLength(1);
    expect(findFileLocations(RG_PLAIN)).toHaveLength(1);
  });
});