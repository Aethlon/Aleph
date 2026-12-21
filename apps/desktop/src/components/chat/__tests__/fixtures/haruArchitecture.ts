import type { GenUiSpec } from '../../../../packages/markdown/GenUIRenderer';

/**
 * Repo-grounded architecture example for GenUI snapshots and regression tests.
 * Every fact comes from AGENTS.md and the checked-in source tree; paths are
 * repository-relative and contain no machine-specific directories.
 */
export const HARU_ARCHITECTURE_SPEC: GenUiSpec = {
  title: 'How a HARU turn moves through the stack',
  subtitle: 'A chat request crossing the React webview, the Rust harness and the host boundary.',
  badge: 'Repo-grounded',
  badgeTone: 'ok',
  vars: {},
  blocks: [
    {
      type: 'metrics',
      items: [
        { label: 'UI', value: 'React 19', delta: 'Vite 7' },
        { label: 'Shell', value: 'Tauri 2', delta: 'typed IPC' },
        { label: 'Harness', value: 'Rust', delta: 'owned loop' },
        { label: 'Themes', value: '16', delta: 'token-driven' },
        { label: 'Editor', value: 'Monaco', delta: 'LSP proxy' },
        { label: 'Memory', value: 'Vanta', delta: 'code-aware' },
      ],
    },
    {
      type: 'text',
      body:
        'One turn crosses a small number of owned layers. Expand a stage to see what it owns and the labelled link to the next stage.',
    },
    {
      type: 'flow',
      title: 'Request path',
      description: 'The webview asks, the Rust harness decides, and the host performs scoped work.',
      direction: 'vertical',
      nodes: [
        {
          id: 'webview',
          label: 'React webview',
          role: 'frontend · React 19 + Vite 7',
          status: 'ok',
          detail:
            'The workspace shell hosts chat, editor and agent surfaces. Assistant replies use the shared Markdown renderer and this typed widget renderer.',
          ref: 'frontend/src/components/chat/GenUiRenderer.tsx',
        },
        {
          id: 'ipc',
          label: 'Tauri IPC',
          role: 'commands + events',
          status: 'ok',
          detail:
            'Typed Tauri commands cross the webview boundary; stable event namespaces stream turns, DAGs and infrastructure updates back.',
          ref: 'backend/tauri.conf.json',
        },
        {
          id: 'harness',
          label: 'Harness loop',
          role: 'backend · Rust',
          status: 'ok',
          detail:
            'HARU owns its loop in Rust: parts, coordinator, runner and typed outcomes. opencode is a reference for loop semantics, not a runtime dependency.',
          ref: 'backend/src/agent/run_loop.rs',
        },
        {
          id: 'tools',
          label: 'Tool dispatch',
          role: 'read · edit · run · search',
          status: 'accent',
          detail:
            'The tool registry exposes repository work: file reads and writes, shell jobs, LSP, MCP and search.',
          ref: 'backend/src/agent_tools/registry.rs',
        },
        {
          id: 'shell',
          label: 'Shell jobs',
          role: 'tracked process transport',
          status: 'ok',
          detail:
            'Foreground commands run through the same tracked transport as background jobs, so a steer can promote a running command without losing its log.',
          ref: 'backend/src/background/shell.rs',
        },
        {
          id: 'lsp',
          label: 'LSP proxy',
          role: 'diagnostics + language tools',
          status: 'ok',
          detail:
            'The Rust LSP proxy serves completions, diagnostics, definitions and references to the Monaco editor.',
          ref: 'backend/src/lsp/mod.rs',
        },
        {
          id: 'host',
          label: 'Host boundary',
          role: 'haru-host',
          status: 'ok',
          detail:
            'HaruHost owns workspace and data access, events, the pre-edit checkpoint, cancellation, the approval gate and file/run primitives.',
          ref: 'backend/crates/haru-host',
        },
        {
          id: 'workspace',
          label: 'Workspace',
          role: 'checkout + project data',
          status: 'ok',
          detail:
            'TauriHost implements the host for the desktop app; LocalHost implements the same contract for the headless server.',
          ref: 'backend/src/host.rs',
        },
      ],
      edges: [
        { from: 'webview', to: 'ipc', label: 'invoke' },
        { from: 'ipc', to: 'harness', label: 'dispatch turn' },
        { from: 'harness', to: 'tools', label: 'call tool' },
        { from: 'tools', to: 'shell', label: 'long job' },
        { from: 'tools', to: 'lsp', label: 'editor request' },
        { from: 'shell', to: 'host', label: 'tracked process' },
        { from: 'lsp', to: 'host', label: 'stdio session' },
        { from: 'host', to: 'workspace', label: 'scoped read/write' },
      ],
    },
    {
      type: 'checklist',
      title: 'What the host boundary owns',
      items: [
        { id: 'fs', label: 'Workspace and data-directory access', done: true },
        { id: 'checkpoint', label: 'Pre-edit git checkpoint', done: true },
        { id: 'approval', label: 'Approval gate and cancellation', done: true },
        { id: 'events', label: 'Event delivery to the webview', done: true },
      ],
    },
  ],
  footer: 'Sources: AGENTS.md · frontend/src/components/chat · backend/src/agent · backend/crates/haru-host',
};

/** A short linear flow: auto direction can read horizontally on wide chat. */
export const HARU_SHORT_FLOW_SPEC: GenUiSpec = {
  title: 'A focused edit',
  vars: {},
  blocks: [
    {
      type: 'flow',
      nodes: [
        { id: 'read', label: 'Read the file', role: 'source', status: 'done' },
        { id: 'edit', label: 'Apply the edit', role: 'patch', status: 'done' },
        { id: 'check', label: 'Run the focused check', role: 'verify', status: 'ok' },
      ],
      edges: [
        { from: 'read', to: 'edit', label: 'context' },
        { from: 'edit', to: 'check', label: 'verify' },
      ],
    },
  ],
};
