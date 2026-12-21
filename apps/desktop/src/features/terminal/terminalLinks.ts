/**
 * Clickable links for the terminal pane.
 *
 * Three jobs, all of them about *where an activated link goes*:
 *
 *  1. `file:line[:col]` output - rustc/cargo, `tsc`, `rg`, eslint, or anything
 *     else that prints a location - is opened in HARU's editor on that line,
 *     through the same `openSlidePanel` + `haru:goto-line` pair the Git panel's
 *     conflict "reveal" uses. Not an external app, not a new tab somewhere else.
 *  2. http/https links go to the OS browser through `@tauri-apps/plugin-opener`.
 *     The addon's default handler is `window.open()`, which in a Tauri webview
 *     means a stray browser window floating outside the app.
 *  3. OSC 8 hyperlinks - what modern shells, `ls --hyperlink` and half the
 *     developer tooling emit - are routed through the terminal's `linkHandler`
 *     option. xterm core registers `OscLinkProvider` for those by itself; what
 *     it does *without* a handler is `confirm()` and then `window.open()`, so
 *     installing the handler is what turns OSC 8 links into in-app links.
 *
 * Path links additionally require ctrl/cmd on click: a plain click in a terminal
 * is a selection gesture, and VS Code gates its links the same way. The pointer
 * cursor only appears while the modifier is held, so the affordance never
 * promises a click that would do nothing. A URL keeps the plain click it always
 * had - it opens the system browser, costs nothing in the app, and xterm already
 * suppresses the activation when the drag was a text selection.
 */
import type { ILink, ILinkHandler, ILinkProvider, Terminal } from 'xterm';
import { openUrl } from '@tauri-apps/plugin-opener';
import { useStore } from '../../store';

/** The slice of a mouse event the modifier guard reads. */
export interface LinkModifierState {
  ctrlKey?: boolean;
  metaKey?: boolean;
}

/** A `path:line[:col]` location as printed by a tool, before resolution. */
export interface FileLocation {
  /** Path exactly as printed, before it is resolved against the terminal cwd. */
  path: string;
  /** 1-based, the way every one of these tools counts. */
  line: number;
  /** 1-based column when the tool printed one, else null. */
  column: number | null;
}

export interface FileLocationMatch extends FileLocation {
  /** Offset of the match within the scanned line. */
  index: number;
  /** The exact text that matched - the label the terminal underlines. */
  text: string;
}

/**
 * A location is a run of path-ish characters followed by either a `:line[:col]`
 * tail or tsc's `(line,col)` tail.
 *
 * Whitespace, quotes, backticks and the shell's `;`/`*`/`,` punctuation are
 * excluded from the path body so a match stops at a token edge (`cargo`'s
 * `-->` marker is therefore not swallowed into the path). The second number of
 * the `:line:col` tail is greedy so `src/main.rs:120:5` - rg's
 * `file:line:col:text` form - matches all three parts instead of stopping at
 * the line, and the trailing lookahead rejects a number that runs straight into
 * a word (`1.2:3.4`-shaped prose) rather than ending the match.
 */
export const FILE_LOCATION_PATTERN =
  /[^\s"'`<>|,;*]+?(?::\d+(?::\d+)?|\(\d+,\d+\))(?![\w/\\])/g;

/** tsc: `src/app.ts(12,5): error TS2345: ...` */
const TSC_LOCATION = /^(.+?)\((\d+),(\d+)\)$/;
/** everything else: `path:line` / `path:line:col` (rustc, cargo, rg, eslint). */
const COLON_LOCATION = /^(.+?):(\d+)(?::(\d+))?$/;

const WINDOWS_DRIVE = /^[A-Za-z]:[\\/]/;
/** POSIX absolute, Windows-rooted and UNC (`\\server\share`). */
const ROOTED = /^[\\/]/;
/** A real file extension - the one thing that makes a bare name a filename. */
const FILE_EXTENSION = /\.[A-Za-z][A-Za-z0-9_+-]{0,9}$/;
/**
 * A URI scheme. At least two characters, so `C:\src` is a path and `ab:` is not.
 * This is what keeps `https://host:8080` - which the scanner hands us whole -
 * out of the file provider, where the web-link provider already owns it.
 */
const URI_SCHEME = /^[A-Za-z][A-Za-z0-9+.-]+:/;

/**
 * Whether a matched token could be a file path at all.
 *
 * Deliberately conservative: an absolute path (drive-lettered or rooted) is
 * taken on sight, anything else has to end in a file extension. That is what
 * separates `src/main.rs:4` and `file.rs:10` from prose with a slash in it, and
 * it is why `main:10` (no extension) is left as plain text - the same trade
 * VS Code makes.
 */
export function looksLikeFilePath(path: string): boolean {
  if (!path || /\s/.test(path)) return false;
  if (URI_SCHEME.test(path)) return false;
  if (WINDOWS_DRIVE.test(path) || ROOTED.test(path)) return true;
  return FILE_EXTENSION.test(path);
}

function toFileLocation(path: string, line: string, column?: string): FileLocation | null {
  const trimmed = path.trim();
  if (!looksLikeFilePath(trimmed)) return null;
  const lineNumber = Number(line);
  if (!Number.isInteger(lineNumber) || lineNumber < 1) return null;
  const columnNumber = column === undefined ? null : Number(column);
  if (columnNumber !== null && (!Number.isInteger(columnNumber) || columnNumber < 1)) return null;
  return { path: trimmed, line: lineNumber, column: columnNumber };
}

/**
 * Parse one candidate token into a location, or null when it is not one.
 * Both shapes every compiler on earth prints are accepted: tsc's
 * `file(line,col)` and rustc/rg/eslint's `file:line[:col]`.
 */
export function parseFileLocation(text: string): FileLocation | null {
  const tsc = TSC_LOCATION.exec(text);
  if (tsc) return toFileLocation(tsc[1], tsc[2], tsc[3]);
  const colon = COLON_LOCATION.exec(text);
  if (colon) return toFileLocation(colon[1], colon[2], colon[3]);
  return null;
}

/** Every file location in one terminal line, left to right. */
export function findFileLocations(line: string): FileLocationMatch[] {
  // A fresh regex per call: the exported pattern is stateful (`/g` +
  // lastIndex) and must not leak a scan position between lines or callers.
  const scanner = new RegExp(FILE_LOCATION_PATTERN.source, 'g');
  const found: FileLocationMatch[] = [];
  let match: RegExpExecArray | null;
  while ((match = scanner.exec(line)) !== null) {
    const location = parseFileLocation(match[0]);
    if (location) found.push({ ...location, index: match.index, text: match[0] });
  }
  return found;
}

/** True for `http:`/`https:` only - the schemes the OS browser is trusted with. */
export function isHttpUrl(uri: string): boolean {
  try {
    const protocol = new URL(uri).protocol;
    return protocol === 'http:' || protocol === 'https:';
  } catch {
    return false;
  }
}

/**
 * `file:///C:/src/main.rs` -> `C:/src/main.rs`, `file:///home/u/a.rs` ->
 * `/home/u/a.rs`. Anything that is not a `file:` URI returns null, so an
 * unknown scheme never reaches the editor path.
 */
export function fileUriToPath(uri: string): string | null {
  if (!/^file:/i.test(uri)) return null;
  let rest = uri.slice(uri.indexOf(':') + 1).replace(/^\/\//, '');
  try {
    rest = decodeURIComponent(rest);
  } catch {
    // A stray `%` in the URI: the raw text is still the better guess.
  }
  // `file:///C:/x` puts the drive letter behind the leading slash; POSIX paths
  // have nothing to strip.
  const drive = /^\/([A-Za-z]:)/.exec(rest);
  if (drive) rest = rest.slice(1);
  return rest || null;
}

/**
 * Resolve a printed path against the terminal's cwd. Relative paths are what
 * `cargo` and `rg` print when run inside a project, and the editor only opens
 * real paths, so this is what makes `src/main.rs:4` land on the right file.
 */
export function resolveLinkPath(path: string, cwd: string): string {
  if (WINDOWS_DRIVE.test(path) || ROOTED.test(path)) return path;
  const base = cwd.trim();
  if (!base) return path;
  const separator = base.includes('\\') && !base.includes('/') ? '\\' : '/';
  const relative = path.replace(/^\.[\\/]/, '').replace(/[\\/]/g, separator);
  return `${base.replace(/[\\/]+$/, '')}${separator}${relative}`;
}

/** The seams the pane wires up: HARU's editor, the shell's cwd, the OS browser. */
export interface TerminalLinkDeps {
  /** Put a file in an editor tab - HARU's single open-file path. */
  openFile: (path: string) => Promise<void>;
  /** The terminal's live cwd, so relative locations can be resolved. */
  cwd: () => string;
  /** Hand a URL to the OS. Never `window.open`. */
  openExternal: (url: string) => Promise<void>;
  /** Surface a failure the user can do something about. */
  onError: (message: string) => void;
}

export const terminalLinkDeps: TerminalLinkDeps = {
  openFile: (path) => useStore.getState().openSlidePanel(path),
  cwd: () => useStore.getState().currentDir,
  openExternal: (url) => openUrl(url),
  onError: (message) => {
    useStore.getState().addNotification(message, 'error');
  },
};

/**
 * Open a file in HARU's editor and put the caret on the line.
 *
 * This is the same two-step the Git panel's conflict "reveal" uses: put the
 * file in a tab first, then fire `haru:goto-line`. The event is dispatched even
 * when the tab could not be opened, so a pane that refuses the tab (full, or a
 * binary file) still lands the caret if the file is already on screen.
 */
export function openFileInEditor(
  path: string,
  line = 1,
  column = 1,
  deps: TerminalLinkDeps = terminalLinkDeps,
): void {
  void (async () => {
    try {
      await deps.openFile(path);
    } catch {
      /* already open, or the pane is full */
    }
    window.dispatchEvent(
      new CustomEvent('haru:goto-line', { detail: { path, line, column } }),
    );
  })();
}

/** Open an http(s) link in the system browser. Every other scheme is dropped. */
export function openExternalUrl(url: string, deps: TerminalLinkDeps = terminalLinkDeps): void {
  if (!isHttpUrl(url)) return;
  void deps
    .openExternal(url)
    .catch(() => deps.onError(`Could not open ${url}`));
}

/**
 * Route one activated URI. http(s) leaves for the browser; a `file:` URI (and a
 * plain path, for the tools that emit one without a scheme) opens in the editor
 * with its `:line:col` honoured. `mailto:`, `vscode:`, `javascript:` and friends
 * are dropped on purpose - the webview must not be what decides to navigate to
 * a scheme nothing here understands.
 */
export function activateTerminalLink(
  text: string,
  deps: TerminalLinkDeps = terminalLinkDeps,
): void {
  if (isHttpUrl(text)) {
    openExternalUrl(text, deps);
    return;
  }
  const fromUri = fileUriToPath(text);
  const path = fromUri ?? text;
  const location = parseFileLocation(path);
  if (!location) {
    // A `file:` URI with no `:line` is still a file - open it at the top. A bare
    // token that merely looked like a path is not, and is dropped here.
    if (!fromUri || !looksLikeFilePath(path)) return;
    openFileInEditor(resolveLinkPath(path, deps.cwd()), 1, 1, deps);
    return;
  }
  openFileInEditor(
    resolveLinkPath(location.path, deps.cwd()),
    location.line,
    location.column ?? 1,
    deps,
  );
}

/**
 * Modifier-click gate for a path link. Without it every click on a link-looking
 * word eats the selection the user was dragging out, and a terminal is where
 * people select text most.
 */
export function shouldActivateLink(event: LinkModifierState): boolean {
  return event.ctrlKey === true || event.metaKey === true;
}

/**
 * The pointer cursor is the affordance that says "this click will do
 * something", so for a path link it is only correct while ctrl/cmd is held.
 * xterm tracks `decorations.pointerCursor` per hovered link and applies the
 * `xterm-cursor-pointer` class, so flipping it on modifier changes is enough.
 */
export interface ModifierCursor {
  hover(link: ILink, modifierHeld: boolean): void;
  leave(): void;
  modifierChanged(held: boolean): void;
}

export function createModifierCursor(): ModifierCursor {
  let hovered: ILink | null = null;
  let held = false;
  const apply = () => {
    if (hovered?.decorations) hovered.decorations.pointerCursor = held;
  };
  return {
    hover(link, modifierHeld) {
      hovered = link;
      held = modifierHeld;
      apply();
    },
    leave() {
      hovered = null;
      apply();
    },
    modifierChanged(next) {
      held = next;
      apply();
    },
  };
}

/**
 * Feed ctrl/cmd state to the cursor. Pressing the modifier while already
 * hovering sends no mouse event, so without this the cursor would never appear
 * until the mouse moved.
 */
export function watchModifierKeys(
  target: EventTarget | null | undefined,
  cursor: ModifierCursor,
): () => void {
  if (!target || typeof target.addEventListener !== 'function') return () => {};
  const isModifier = (event: Event) => {
    const key = (event as KeyboardEvent).key;
    return key === 'Control' || key === 'Meta';
  };
  // keydown and keyup are tracked separately: a keyup has to CLEAR the state,
  // and a non-modifier keypress (shift, say) must leave it alone rather than
  // dropping it back to false.
  const onKeyDown = (event: Event) => {
    if (isModifier(event)) cursor.modifierChanged(true);
  };
  const onKeyUp = (event: Event) => {
    if (isModifier(event)) cursor.modifierChanged(false);
  };
  const clear = () => cursor.modifierChanged(false);
  target.addEventListener('keydown', onKeyDown);
  target.addEventListener('keyup', onKeyUp);
  window.addEventListener('blur', clear);
  return () => {
    target.removeEventListener('keydown', onKeyDown);
    target.removeEventListener('keyup', onKeyUp);
    window.removeEventListener('blur', clear);
  };
}

function readBufferLine(terminal: Terminal, line: number): string {
  try {
    return terminal.buffer.active.getLine(line - 1)?.translateToString(true) ?? '';
  } catch {
    return '';
  }
}

/**
 * `file:line[:col]` link provider, registered next to the web-links addon.
 *
 * Built on `ILinkProvider` rather than the addon's `urlRegex` hook because the
 * addon validates every match with `new URL()` - a file path is not a URL - and
 * because the modifier gate needs per-link `decorations`.
 */
export function createFileLinkProvider(
  terminal: Terminal,
  deps: TerminalLinkDeps = terminalLinkDeps,
  cursor: ModifierCursor = createModifierCursor(),
): ILinkProvider {
  return {
    provideLinks(y: number, callback: (links: ILink[] | undefined) => void): void {
      const text = readBufferLine(terminal, y);
      const links = findFileLocations(text).map<ILink>((match) => {
        const link: ILink = {
          text: match.text,
          // Link ranges are 1-based and inclusive on both ends.
          range: {
            start: { x: match.index + 1, y },
            end: { x: match.index + match.text.length, y },
          },
          // Underlined (it is a link), but no pointer until ctrl/cmd is down.
          decorations: { pointerCursor: false, underline: true },
          activate: (event: MouseEvent) => {
            if (!shouldActivateLink(event)) return;
            openFileInEditor(
              resolveLinkPath(match.path, deps.cwd()),
              match.line,
              match.column ?? 1,
              deps,
            );
          },
        };
        // The hovered link is handed back to the cursor by reference: xterm
        // swaps in its own `decorations` accessor once a link is current, so a
        // captured copy would flip the wrong object's cursor.
        link.hover = (event: MouseEvent) => cursor.hover(link, shouldActivateLink(event));
        link.leave = () => cursor.leave();
        return link;
      });
      callback(links.length ? links : undefined);
    },
  };
}

/** The `WebLinksAddon` handler: http(s) to the OS browser, nothing else. */
export function createWebLinkHandler(
  deps: TerminalLinkDeps = terminalLinkDeps,
): (event: MouseEvent, uri: string) => void {
  return (_event, uri) => openExternalUrl(uri, deps);
}

/**
 * OSC 8 handler. `allowNonHttpProtocols` is what lets `file:` links through
 * xterm's own http-only guard - the scheme is then re-checked by
 * {@link activateTerminalLink}, so the extra reach never means extra trust.
 *
 * The gate follows the destination, not the provider: a URL behaves like the
 * web-links provider's links (plain click, straight to the browser), anything
 * that would open a tab in the editor needs the modifier, exactly like a
 * `file:line:col` link typed by `cargo`.
 */
export function createOscLinkHandler(deps: TerminalLinkDeps = terminalLinkDeps): ILinkHandler {
  return {
    activate: (event, text) => {
      if (!isHttpUrl(text) && !shouldActivateLink(event)) return;
      activateTerminalLink(text, deps);
    },
    hover: () => {},
    leave: () => {},
    allowNonHttpProtocols: true,
  };
}

export interface InstalledTerminalLinks {
  dispose(): void;
}

/**
 * Install both halves on a live terminal: the path provider (explicitly
 * registered) and the OSC 8 handler (the terminal option). Returns a disposer
 * that restores whatever `linkHandler` was there before, so a torn-down pane
 * cannot leave a handler behind.
 */
export function installTerminalLinks(
  terminal: Terminal,
  deps: TerminalLinkDeps = terminalLinkDeps,
): InstalledTerminalLinks {
  const cursor = createModifierCursor();
  const unwatch = watchModifierKeys(terminal.element, cursor);
  const provider = terminal.registerLinkProvider(createFileLinkProvider(terminal, deps, cursor));
  const previous = terminal.options.linkHandler ?? null;
  terminal.options.linkHandler = createOscLinkHandler(deps);
  return {
    dispose() {
      unwatch();
      provider.dispose();
      terminal.options.linkHandler = previous;
    },
  };
}