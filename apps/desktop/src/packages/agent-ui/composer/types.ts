// --- Composer core shared types ---------------------------------------------
// Extracted from CommandInputWidget so a second agentic window can reuse
// @mentions, slash-actions and the model picker without the chat chrome.

/** A file/folder resolved by the @ mention engine. */
export interface ComposerMention {
  path: string;
  label: string;
}

/** Where a slash action came from. `mcp` items are registered at runtime. */
export type ComposerActionSource = 'builtin' | 'skill' | 'mcp';

/** Context handed to ComposerAction.run when the user picks it. */
export interface ComposerActionRunContext {
  /** Current session root directory (null when unset). */
  projectRoot: string | null;
  /** Current draft text (untrimmed). */
  input: string;
  /** Replace the draft text. */
  setInput: (val: string) => void;
}

/**
 * A slash-menu entry. Builtins carry `run`; skills are inserted as
 * `/skill:<title>` text by the slash hook; MCP items should provide `run`.
 */
export interface ComposerAction {
  id: string;
  /** Displayed command, e.g. `/commit` (builtin) or bare skill name (skill). */
  title: string;
  description?: string;
  source: ComposerActionSource;
  icon?: unknown;
  run?: (ctx: ComposerActionRunContext) => void | Promise<void>;
}

/** A model entry as returned by the provider models catalog. */
export interface ComposerModelOption {
  id: string;
  name?: string;
  context?: number;
  supports_thinking: boolean;
  thinking_levels: string[];
}

/** Ambient context a composer host provides to the core. */
export interface ComposerContext {
  projectRoot: string | null;
}
