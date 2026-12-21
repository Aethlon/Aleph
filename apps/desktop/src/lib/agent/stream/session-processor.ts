import { globalEventBus, EventBus } from './event-bus';
import type { MessagePart, StreamEvent, TextPart, ReasoningPart, ToolPart } from './types';

function hasType(e: unknown, type: string): boolean {
  return typeof e === 'object' && e != null && (e as { type?: unknown }).type === type;
}
function isTextDelta(e: unknown): e is StreamEvent & { type: 'text_delta'; content: string } {
  return hasType(e, 'text_delta');
}
function isReasoningDelta(e: unknown): e is StreamEvent & { type: 'reasoning_delta'; content: string } {
  return hasType(e, 'reasoning_delta');
}
function isToolCallStart(e: unknown): e is StreamEvent & { type: 'tool_call_start'; id: string; name: string; arguments: Record<string, unknown> } {
  return hasType(e, 'tool_call_start');
}
function isToolCallEnd(e: unknown): e is StreamEvent & { type: 'tool_call_end'; id: string; name: string; output: string } {
  return hasType(e, 'tool_call_end');
}
function isFileChanged(e: unknown): e is StreamEvent & { type: 'file_changed'; path: string; action: string } {
  return hasType(e, 'file_changed');
}
function isStepFinish(e: unknown): e is StreamEvent & { type: 'step_finish'; files_changed?: string[]; usage?: { prompt_tokens?: number; completion_tokens?: number; total_tokens?: number; cost?: number } } {
  return hasType(e, 'step_finish');
}
function isFinish(e: unknown): e is StreamEvent & { type: 'finish'; explanation: string; summary?: string } {
  return hasType(e, 'finish');
}
function isError(e: unknown): e is StreamEvent & { type: 'error'; message: string; recoverable: boolean } {
  return hasType(e, 'error');
}
function isPhaseEntered(e: unknown): e is StreamEvent & { type: 'phase_entered'; stage: string; session_id?: string } {
  return hasType(e, 'phase_entered');
}
function isMemoryUpdated(e: unknown): e is StreamEvent & { type: 'memory_updated'; scope: string; kind: string; summary?: string; session_id?: string } {
  return hasType(e, 'memory_updated');
}
/** `session.tool.blocked` is a bare `{ name, reason }` session event - the
 *  harness refuses a repeated tool call BEFORE it executes, so no
 *  `tool_call_start`/`tool_call_end` pair exists for it. */
function isToolBlocked(e: unknown): e is { name: string; reason: string } {
  if (typeof e !== 'object' || e == null) return false;
  const p = e as Record<string, unknown>;
  return typeof p.name === 'string' && typeof p.reason === 'string';
}

export interface StreamState {
  parts: MessagePart[];
  currentText: TextPart | null;
  currentReasoning: ReasoningPart | null;
  toolCalls: Map<string, ToolPart>;
  modifiedFiles: Set<string>;
  error: string | null;
  isComplete: boolean;
  isStreaming: boolean;
  phase?: string;
  memoryUpdates: string[];
  /**
   * Tools the harness loop guard refused, keyed by tool id. The UI reads this
   * to draw a distinct `blocked` state - a refusal is neither a success nor a
   * failure, and it never produces a `tool_call_end`.
   */
  blockedTools: Map<string, string>;
}

function createInitialState(): StreamState {
  return {
    parts: [],
    currentText: null,
    currentReasoning: null,
    toolCalls: new Map(),
    modifiedFiles: new Set(),
    error: null,
    isComplete: false,
    isStreaming: false,
    phase: undefined,
    memoryUpdates: [],
    blockedTools: new Map(),
  };
}

export type StateListener = (state: StreamState) => void;

export class SessionProcessor {
  private state: StreamState = createInitialState();
  private bus: EventBus;
  private unsubscribes: (() => void)[] = [];
  private listeners = new Set<StateListener>();

  constructor() {
    this.bus = globalEventBus;
  }

  start(): void {
    this.state = createInitialState();
    this.state.isStreaming = true;

    this.unsubscribes.push(
      this.bus.on('agent-stream:text_delta', (event) => {
        if (isTextDelta(event)) this.handleTextDelta(event.content);
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:reasoning_delta', (event) => {
        if (isReasoningDelta(event)) this.handleReasoningDelta(event.content);
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:tool_call_start', (event) => {
        if (isToolCallStart(event)) {
          this.handleToolCallStart(event.id, event.name, event.arguments);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:tool_call_end', (event) => {
        if (isToolCallEnd(event)) {
          this.handleToolCallEnd(event.id, event.output);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:file_changed', (event) => {
        if (isFileChanged(event)) {
          this.handleFileChanged(event.path, event.action);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:step_finish', (event) => {
        if (isStepFinish(event)) {
          this.handleStepFinish(event.files_changed, event.usage);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:finish', (event) => {
        if (isFinish(event)) {
          this.handleFinish(event.explanation, event.summary);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:error', (event) => {
        if (isError(event)) {
          this.handleError(event.message, event.recoverable);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:phase_entered', (event) => {
        if (isPhaseEntered(event)) {
          this.handlePhaseEntered(event.stage);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('agent-stream:memory_updated', (event) => {
        if (isMemoryUpdated(event)) {
          this.handleMemoryUpdated(event.scope, event.kind, event.summary);
        }
      }),
    );
    this.unsubscribes.push(
      this.bus.on('session.tool.blocked', (event) => {
        const payload = (event as { payload?: unknown })?.payload ?? event;
        if (isToolBlocked(payload)) this.handleToolBlocked(payload.name, payload.reason);
      }),
    );
  }

  stop(): void {
    for (const unsub of this.unsubscribes) {
      unsub();
    }
    this.unsubscribes = [];
    this.state.isStreaming = false;
  }

  reset(): void {
    this.stop();
    this.state = createInitialState();
  }

  private handleTextDelta(content: string): void {
    if (!this.state.currentText) {
      this.state.currentText = { type: 'text', text: '', isComplete: false };
      this.state.parts.push(this.state.currentText);
    }
    this.state.currentText.text += content;
    this.notify();
  }

  private handleReasoningDelta(content: string): void {
    if (!this.state.currentReasoning) {
      this.state.currentReasoning = { type: 'reasoning', text: '', isComplete: false };
      this.state.parts.push(this.state.currentReasoning);
    }
    this.state.currentReasoning.text += content;
    this.notify();
  }

  private handleToolCallStart(id: string, name: string, arguments_: Record<string, unknown>): void {
    const tool: ToolPart = { type: 'tool_call', id, name, arguments: arguments_, status: 'running' };
    this.state.toolCalls.set(id, tool);
    this.state.parts.push(tool);
    this.notify();
  }

  /**
   * The harness loop guard (`agent/action_tracker.rs`) refused a repeated tool
   * call before executing it. Attach the refusal to the matching in-flight
   * call when there is one, otherwise record a synthetic part so the refusal
   * is still visible in the transcript.
   *
   * `status: 'pending'` + `error: <reason>` is the type-safe encoding: a
   * blocked call neither ran nor failed, and it will never receive a
   * `tool_call_end`, so it stays pending forever. `chat/tool-summary.ts`
   * decodes the pair into the `blocked` display state.
   */
  private handleToolBlocked(name: string, reason: string): void {
    let target: ToolPart | undefined;
    for (const tool of this.state.toolCalls.values()) {
      if (tool.name !== name) continue;
      if (tool.status === 'running' || tool.status === 'pending') target = tool;
    }

    if (!target) {
      const id = `blocked:${name}:${this.state.parts.length}`;
      target = { type: 'tool_call', id, name, arguments: {}, status: 'pending', error: reason };
      this.state.toolCalls.set(id, target);
      this.state.parts.push(target);
    } else {
      target.status = 'pending';
      target.error = reason;
    }
    this.state.blockedTools.set(target.id, reason);
    this.notify();
  }

  private handleToolCallEnd(id: string, output: string): void {
    const tool = this.state.toolCalls.get(id);
    if (tool) {
      tool.output = output;
      tool.status = output.startsWith('Error:') || output.startsWith('Tool error:') ? 'error' : 'completed';
      this.notify();
    }
  }

  private handleFileChanged(_path: string, _action: string): void {
    this.state.modifiedFiles.add(_path);
    this.notify();
  }

  private handleStepFinish(files_changed?: string[], usage?: { prompt_tokens?: number; completion_tokens?: number; total_tokens?: number; cost?: number }): void {
    if (files_changed) {
      for (const f of files_changed) {
        this.state.modifiedFiles.add(f);
      }
    }
    this.state.parts.push({
      type: 'step',
      files_changed: files_changed ?? [],
      usage: usage ? {
        prompt_tokens: usage.prompt_tokens ?? 0,
        completion_tokens: usage.completion_tokens ?? 0,
        total_tokens: usage.total_tokens ?? 0,
        cost: usage.cost ?? 0,
      } : undefined,
    });
    this.state.currentText = null;
    this.state.currentReasoning = null;
    this.notify();
  }

  private handleFinish(explanation: string, _summary?: string): void {
    // When streaming is active the explanation was already accumulated via
    // text_delta events — don't append it again. Only add if there is no
    // existing text part, or if the existing text is empty.
    if (explanation) {
      if (this.state.currentText) {
        // Check if the explanation is new content not already in the streamed text
        const alreadyStreamed = this.state.currentText.text.length > 0;
        if (!alreadyStreamed) {
          this.state.currentText.text = explanation;
        }
        this.state.currentText.isComplete = true;
      } else {
        // No current text part yet — create one with the explanation
        this.state.currentText = { type: 'text', text: explanation, isComplete: true };
        this.state.parts.push(this.state.currentText);
      }
    }
    if (this.state.currentText) {
      this.state.currentText.isComplete = true;
    }
    if (this.state.currentReasoning) {
      this.state.currentReasoning.isComplete = true;
    }
    this.state.isComplete = true;
    this.state.isStreaming = false;
    this.notify();
  }

  private handleError(message: string, _recoverable: boolean): void {
    this.state.error = message;
    this.state.isStreaming = false;
    if (this.state.currentText) {
      this.state.currentText.isComplete = true;
    }
    if (this.state.currentReasoning) {
      this.state.currentReasoning.isComplete = true;
    }
    this.notify();
  }

  private handlePhaseEntered(stage: string): void {
    this.state.phase = stage;
    this.state.parts.push({ type: 'phase', stage });
    this.notify();
  }

  private handleMemoryUpdated(scope: string, kind: string, summary?: string): void {
    const label = summary ? `[${scope}] ${kind} — ${summary}` : `[${scope}] ${kind}`;
    this.state.memoryUpdates.push(label);
    this.state.parts.push({ type: 'memory', scope, kind, summary });
    this.notify();
  }

  subscribe(listener: StateListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private notify(): void {
    const snapshot = {
      ...this.state,
      toolCalls: new Map(this.state.toolCalls),
      modifiedFiles: new Set(this.state.modifiedFiles),
      memoryUpdates: [...this.state.memoryUpdates],
      blockedTools: new Map(this.state.blockedTools),
    };
    for (const listener of this.listeners) {
      listener(snapshot);
    }
  }

  getState(): Readonly<StreamState> {
    return this.state;
  }
}
