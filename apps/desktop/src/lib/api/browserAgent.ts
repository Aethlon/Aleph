import { invoke } from '../transport';

/**
 * The agent's own browser.
 *
 * This is not the embedded preview iframe and not the DevTools window: it is a
 * dedicated, capability-less Tauri webview that the harness drives through Rust.
 * The page cannot invoke HARU commands, so everything it returns is untrusted
 * data. These wrappers exist for the UI and tests; the model uses the
 * `browser_*` tools with the same semantics.
 */

export interface AgentBrowserTab {
  id: string;
  url: string | null;
  title: string | null;
  active: boolean;
}

export interface AgentBrowserStatus {
  open: boolean;
  url: string | null;
  title: string | null;
  active: string | null;
  tabs: AgentBrowserTab[];
}

export interface AgentBrowserElement {
  ref: string;
  role: string;
  name: string;
  tag: string;
  input_type: string | null;
  value: string | null;
  checked: boolean | null;
  disabled: boolean;
  selector: string;
}

export interface AgentBrowserSnapshot {
  url: string;
  title: string;
  text: string;
  truncated: boolean;
  headings: Array<{ level: number; text: string }>;
  links: Array<{ text: string; href: string }>;
  inputs: Array<Record<string, unknown>>;
  buttons: Array<{ text: string; selector: string }>;
  elements: AgentBrowserElement[];
}

export interface AgentBrowserActionResult {
  ok: boolean;
  url?: string;
  error?: string;
}

/** One element chosen with the in-browser picker. */
export interface AgentBrowserPick {
  ref: string;
  selector: string;
  tag: string;
  text: string;
  id?: string | null;
  classes?: string[];
  rect?: { x: number; y: number; width: number; height: number };
  styles?: Record<string, string>;
  url?: string;
  title?: string;
}

export async function startAgentBrowserPick(): Promise<void> {
  await invoke('browser_agent_pick', { action: 'start' });
}

export async function stopAgentBrowserPick(): Promise<void> {
  await invoke('browser_agent_pick', { action: 'stop' });
}

/** Reads and clears the last pick. `null` means the user has not clicked yet. */
export async function readAgentBrowserPick(): Promise<AgentBrowserPick | null> {
  const result = await invoke<{ ok: boolean; picked: AgentBrowserPick | null }>(
    'browser_agent_pick_result',
  );
  return result?.picked ?? null;
}

/** Open or navigate a tab in the agent browser. Only http(s) URLs without credentials. */
export async function openAgentBrowser(
  url: string,
  goal?: string,
  tabId?: string,
): Promise<AgentBrowserStatus> {
  return invoke<AgentBrowserStatus>('browser_agent_open', {
    url,
    goal: goal ?? null,
    tabId: tabId ?? null,
  });
}

export async function agentBrowserTabs(options: {
  op?: 'list' | 'new' | 'focus' | 'close';
  tabId?: string;
  url?: string;
  goal?: string;
} = {}): Promise<AgentBrowserStatus> {
  return invoke<AgentBrowserStatus>('browser_agent_tabs', {
    op: options.op ?? null,
    tabId: options.tabId ?? null,
    url: options.url ?? null,
    goal: options.goal ?? null,
  });
}

export async function agentBrowserScreenshot(tabId?: string): Promise<{
  ok: boolean;
  tab_id: string;
  path: string;
  bytes: number;
  format: string;
  note: string;
}> {
  return invoke('browser_agent_screenshot', { tabId: tabId ?? null });
}

export async function closeAgentBrowser(): Promise<void> {
  return invoke<void>('browser_agent_close');
}

/** Data-URL preview of a screenshot saved under `browser-screenshots`. */
export async function agentBrowserScreenshotPreview(path: string): Promise<string> {
  return invoke<string>('browser_agent_screenshot_preview', { path });
}

export async function agentBrowserStatus(): Promise<AgentBrowserStatus> {
  return invoke<AgentBrowserStatus>('browser_agent_status');
}

export async function agentBrowserSnapshot(maxChars?: number): Promise<AgentBrowserSnapshot> {
  return invoke<AgentBrowserSnapshot>('browser_agent_snapshot', { maxChars: maxChars ?? null });
}

export async function agentBrowserClick(
  target: { selector?: string; refId?: string },
): Promise<AgentBrowserActionResult> {
  return invoke<AgentBrowserActionResult>('browser_agent_click', {
    selector: target.selector ?? null,
    refId: target.refId ?? null,
  });
}

export async function agentBrowserType(
  target: { selector?: string; refId?: string },
  text: string,
  submit = false,
): Promise<AgentBrowserActionResult> {
  return invoke<AgentBrowserActionResult>('browser_agent_type', {
    selector: target.selector ?? null,
    refId: target.refId ?? null,
    text,
    submit,
  });
}

export async function agentBrowserPress(
  key: string,
  target?: { selector?: string; refId?: string },
  submit = false,
): Promise<AgentBrowserActionResult> {
  return invoke<AgentBrowserActionResult>('browser_agent_press', {
    key,
    selector: target?.selector ?? null,
    refId: target?.refId ?? null,
    submit,
  });
}

export async function agentBrowserHover(target: {
  selector?: string;
  refId?: string;
}): Promise<AgentBrowserActionResult> {
  return invoke<AgentBrowserActionResult>('browser_agent_hover', {
    selector: target.selector ?? null,
    refId: target.refId ?? null,
  });
}

export async function agentBrowserSelect(
  target: { selector?: string; refId?: string },
  value: string,
): Promise<AgentBrowserActionResult & { value?: string }> {
  return invoke('browser_agent_select', {
    selector: target.selector ?? null,
    refId: target.refId ?? null,
    value,
  });
}

export async function agentBrowserCheck(
  target: { selector?: string; refId?: string },
  checked = true,
): Promise<AgentBrowserActionResult & { checked?: boolean }> {
  return invoke('browser_agent_check', {
    selector: target.selector ?? null,
    refId: target.refId ?? null,
    checked,
  });
}

export async function agentBrowserScroll(
  options: { x?: number; y?: number; selector?: string; refId?: string },
): Promise<AgentBrowserActionResult & { x?: number; y?: number }> {
  return invoke('browser_agent_scroll', {
    x: options.x ?? null,
    y: options.y ?? null,
    selector: options.selector ?? null,
    refId: options.refId ?? null,
  });
}

export async function agentBrowserEvaluate<T = unknown>(script: string): Promise<{
  ok: boolean;
  value?: T;
  error?: string;
}> {
  return invoke('browser_agent_evaluate', { script });
}

export async function agentBrowserFind(
  query: string,
  limit?: number,
): Promise<{ ok: boolean; matches: Array<{ ref: string; text: string; tag: string }> }> {
  return invoke('browser_agent_find', { query, limit: limit ?? null });
}

export async function agentBrowserConsole(
  level?: string,
  limit?: number,
): Promise<{
  ok: boolean;
  messages: Array<{ level: string; text: string; ts: number }>;
  errors?: Array<{ message: string; source: string; line: number; ts: number }>;
  dialogs?: Array<{ type: string; message: string; defaultValue: string | null; ts: number }>;
}> {
  return invoke('browser_agent_console', { level: level ?? null, limit: limit ?? null });
}

export async function agentBrowserNetwork(
  limit?: number,
  includeBody?: boolean,
): Promise<{
  ok: boolean;
  requests: Array<{
    method: string;
    url: string;
    status: number | null;
    ok: boolean | null;
    ms: number;
    kind: string;
    error?: string;
    body?: string;
  }>;
}> {
  return invoke('browser_agent_network', {
    limit: limit ?? null,
    includeBody: includeBody ?? null,
  });
}

export async function agentBrowserWait(options: {
  selector?: string;
  text?: string;
  urlContains?: string;
  timeoutMs?: number;
}): Promise<{ met: boolean; page: Record<string, unknown> }> {
  return invoke('browser_agent_wait', {
    selector: options.selector ?? null,
    text: options.text ?? null,
    urlContains: options.urlContains ?? null,
    timeoutMs: options.timeoutMs ?? null,
  });
}
