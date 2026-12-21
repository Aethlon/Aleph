/**
 * Prototype backend contract.
 *
 * The Rust side owns the component graph and the patch transaction; this
 * module is the only place the frontend names its `prototype_*` commands.
 * Component files and previews come from `lib/api/components.ts` - this client
 * only covers context, search, plan, apply and validate.
 *
 * Wire convention: the Rust DTOs are snake_case (`plan_id`, `component_id`,
 * `source_hash`, ...) and are persisted that way under
 * `.haru/prototype/plans/`. We keep snake_case on the wire and translate once,
 * here, into the camelCase UI model.
 *
 * A command that is not registered in this build is a real state, not an
 * error to hide: {@link PrototypeUnavailableError} lets the UI say
 * "unavailable" instead of pretending a patch was planned or applied.
 */

import { invoke } from '../transport';

export type PrototypeChangeKind =
  | 'padding'
  | 'gap'
  | 'radius'
  | 'color'
  | 'fontSize'
  | 'variant'
  | 'prop';

/** One deterministic edit. `property` is required for `prop` (the prop name). */
export interface PrototypeChange {
  kind: PrototypeChangeKind;
  property?: string;
  value: string | number;
  selector?: string;
}

export interface PrototypeFile {
  path: string;
  content: string;
  hash?: string;
}

export interface PrototypeProp {
  name: string;
  type: string;
  value?: string;
  file?: string;
  line?: number;
}

export interface PrototypeToken {
  name: string;
  value: string | null;
  file?: string;
  line?: number;
}

export interface PrototypeUsage {
  file: string;
  line?: number;
  snippet?: string;
}

export interface PrototypeSymbol {
  name: string;
  kind: string;
  file?: string;
}

/** The component graph entry the inspector renders. */
export interface PrototypeComponentContext {
  id: string;
  name: string;
  description?: string;
  entry?: string;
  files: PrototypeFile[];
  props: PrototypeProp[];
  tokens: PrototypeToken[];
  usages: PrototypeUsage[];
  symbols: PrototypeSymbol[];
  vantaAvailable: boolean;
  sourceRevision?: string;
}

export interface PrototypePlanEdit {
  kind: 'style' | 'prop';
  property: string;
  oldValue: string;
  newValue: string;
  oldText: string;
  newText: string;
  line?: number;
}

export interface PrototypeTokenUse {
  token: string;
  value: string;
  requested: string;
}

/** A planned, not yet applied, patch. `planId` is the apply handle. */
export interface PrototypePatchPlan {
  planId: string;
  componentId: string;
  file: string;
  diff: string;
  beforeHash: string;
  afterHash: string;
  edits: PrototypePlanEdit[];
  tokenUses: PrototypeTokenUse[];
  summary?: string;
}

export interface PrototypeApplyResult {
  planId: string;
  applied: boolean;
  componentId?: string;
  file?: string;
  projectPath?: string;
  backup?: string;
  message?: string;
}

export interface PrototypeCheck {
  check: string;
  status: 'pass' | 'warn' | 'fail' | 'skipped' | string;
  file?: string;
  line?: number;
  message: string;
  source?: string;
}

export interface PrototypeValidation {
  ok: boolean;
  errors: string[];
  warnings: string[];
  checks: PrototypeCheck[];
  componentId?: string;
}

export interface PrototypeSearchHit {
  id: string;
  name: string;
  description?: string;
}

/** Every command this module invokes. */
export const PROTOTYPE_COMMANDS = [
  'prototype_component_context',
  'prototype_search_components',
  'prototype_plan_patch',
  'prototype_apply_patch',
  'prototype_validate',
] as const;

export type PrototypeCommand = (typeof PROTOTYPE_COMMANDS)[number];

/** Raised when the backend has not registered the prototype commands. */
export class PrototypeUnavailableError extends Error {
  constructor(readonly command: string) {
    super(`Prototype backend is unavailable: ${command} is not registered.`);
    this.name = 'PrototypeUnavailableError';
  }
}

export function isPrototypeUnavailable(cause: unknown): cause is PrototypeUnavailableError {
  return cause instanceof PrototypeUnavailableError;
}

/**
 * Tauri rejects an unknown command with a message like "Command x not found".
 * A permission denial ("not allowed") is a normal command error, not a
 * missing backend, so it must not be classified as unavailable.
 */
function isMissingCommand(cause: unknown): boolean {
  const text = cause instanceof Error ? cause.message : typeof cause === 'string' ? cause : '';
  return /command .* not found|unknown command|no such command|not registered/i.test(text);
}

async function call<T>(command: string, args: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (cause) {
    if (isMissingCommand(cause)) throw new PrototypeUnavailableError(command);
    throw cause instanceof Error ? cause : new Error(String(cause));
  }
}

/* -- Wire decoding --------------------------------------------------------- */
// Helpers accept `unknown` on purpose: a stale backend is a real input, and a
// response that does not match the contract should produce one clear error
// instead of a half-populated object.

function record(value: unknown, what: string): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) {
    throw new Error(`Prototype backend returned no ${what} object.`);
  }
  return value as Record<string, unknown>;
}

function maybeRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function text(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined;
}

function requiredText(source: Record<string, unknown>, key: string): string {
  const value = text(source[key]);
  if (!value) throw new Error(`Prototype backend response is missing '${key}'.`);
  return value;
}

function number(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

function list(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function formatCheck(check: PrototypeCheck): string {
  const where = check.file ? `${check.file}${check.line !== undefined ? `:${check.line}` : ''}: ` : '';
  return `${where}${check.message || check.check}`;
}

export function adaptComponentContext(raw: unknown): PrototypeComponentContext {
  const wire = record(raw, 'component context');
  const files: PrototypeFile[] = list(wire.files).map((entry) => {
    const file = record(entry, 'component file');
    return {
      path: requiredText(file, 'path'),
      content: text(file.content) ?? '',
      hash: text(file.hash),
    };
  });

  const props: PrototypeProp[] = list(wire.props).flatMap((entry) => {
    const prop = maybeRecord(entry);
    const name = prop && text(prop.name);
    if (!prop || !name) return [];
    return [{
      name,
      type: text(prop.prop_type) ?? text(prop.kind) ?? 'prop',
      value: text(prop.value),
      file: text(prop.file),
      line: number(prop.line),
    }];
  });

  const tokens: PrototypeToken[] = list(wire.tokens).flatMap((entry) => {
    const token = maybeRecord(entry);
    const name = token && text(token.name);
    if (!token || !name) return [];
    return [{
      name,
      value: text(token.value) ?? null,
      file: text(token.file),
      line: number(token.line),
    }];
  });

  const vanta = maybeRecord(wire.vanta);
  const symbols: PrototypeSymbol[] = list(vanta?.symbols).flatMap((entry) => {
    const symbol = maybeRecord(entry);
    const name = symbol && text(symbol.name);
    if (!symbol || !name) return [];
    return [{ name, kind: text(symbol.kind) ?? 'symbol', file: text(symbol.path) }];
  });

  const vantaUsages: PrototypeUsage[] = list(vanta?.usages).flatMap((entry) => {
    const usage = maybeRecord(entry);
    if (!usage) return [];
    const from = text(usage.from) ?? 'unknown';
    const to = text(usage.to) ?? 'unknown';
    return [{ file: from, snippet: `${from} → ${to} (${text(usage.kind) ?? 'reference'})` }];
  });

  const usages: PrototypeUsage[] = list(wire.usages).length
    ? list(wire.usages).flatMap((entry) => {
        const usage = maybeRecord(entry);
        const file = usage && text(usage.file);
        if (!usage || !file) return [];
        return [{ file, line: number(usage.line), snippet: text(usage.snippet) }];
      })
    : vantaUsages;

  return {
    id: requiredText(wire, 'id'),
    name: requiredText(wire, 'name'),
    description: text(wire.description) ?? '',
    entry: text(wire.entry),
    files,
    props,
    tokens,
    usages,
    symbols,
    vantaAvailable: vanta?.available === true,
    sourceRevision: text(wire.source_revision),
  };
}

export function adaptPatchPlan(raw: unknown): PrototypePatchPlan {
  const wire = record(raw, 'patch plan');
  const edits: PrototypePlanEdit[] = list(wire.edits).flatMap((entry) => {
    const edit = maybeRecord(entry);
    if (!edit) return [];
    return [{
      kind: text(edit.kind) === 'prop' ? 'prop' : 'style',
      property: text(edit.property) ?? '',
      oldValue: text(edit.old_value) ?? '',
      newValue: text(edit.new_value) ?? '',
      oldText: text(edit.old_text) ?? '',
      newText: text(edit.new_text) ?? '',
      line: number(edit.line),
    }];
  });
  const tokenUses: PrototypeTokenUse[] = list(wire.token_uses).flatMap((entry) => {
    const use = maybeRecord(entry);
    if (!use) return [];
    return {
      token: text(use.token) ?? '',
      value: text(use.value) ?? '',
      requested: text(use.requested) ?? '',
    } satisfies PrototypeTokenUse;
  }).filter((use) => use.token);
  return {
    planId: requiredText(wire, 'plan_id'),
    componentId: requiredText(wire, 'component_id'),
    file: requiredText(wire, 'file'),
    diff: text(wire.diff) ?? '',
    beforeHash: text(wire.before_hash) ?? '',
    afterHash: text(wire.after_hash) ?? '',
    edits,
    tokenUses,
    summary: edits.length ? `${edits.length} edit(s) in ${requiredText(wire, 'file')}` : undefined,
  };
}

export function adaptApplyResult(raw: unknown): PrototypeApplyResult {
  const wire = record(raw, 'apply result');
  return {
    planId: requiredText(wire, 'plan_id'),
    applied: wire.applied === true,
    componentId: text(wire.component_id),
    file: text(wire.file),
    projectPath: text(wire.project_path),
    backup: text(wire.backup),
    message: text(wire.message),
  };
}

export function adaptValidation(raw: unknown): PrototypeValidation {
  const wire = record(raw, 'validation report');
  const checks: PrototypeCheck[] = list(wire.checks).flatMap((entry) => {
    const check = maybeRecord(entry);
    if (!check) return [];
    return [{
      check: text(check.check) ?? 'check',
      status: text(check.status) ?? 'skipped',
      file: text(check.file),
      line: number(check.line),
      message: text(check.message) ?? '',
      source: text(check.source),
    }];
  });
  return {
    ok: wire.ok === true,
    errors: checks.filter((check) => check.status === 'fail').map(formatCheck),
    warnings: checks.filter((check) => check.status === 'warn').map(formatCheck),
    checks,
    componentId: text(wire.component_id),
  };
}

export function adaptSearchHits(raw: unknown): PrototypeSearchHit[] {
  return list(raw).flatMap((entry) => {
    const hit = maybeRecord(entry);
    const id = hit && text(hit.id);
    if (!hit || !id) return [];
    return [{ id, name: text(hit.name) ?? id, description: text(hit.description) }];
  });
}

/* -- Change mapping -------------------------------------------------------- */

const STYLE_PROPERTIES: Partial<Record<PrototypeChangeKind, string>> = {
  padding: 'padding',
  gap: 'gap',
  radius: 'border-radius',
  color: 'color',
  fontSize: 'font-size',
};

/**
 * Translate one UI change into the backend's `PatchChange`. Values become
 * strings (the Rust DTO is `String`) and UI kinds become CSS properties or prop
 * names. An unknown kind is rejected instead of silently planning nothing.
 */
export function toWireChanges(changes: PrototypeChange[]): Record<string, unknown>[] {
  return changes.map((change) => {
    const value = String(change.value).trim();
    if (!value) throw new Error(`The ${change.kind} change needs a value.`);
    if (change.kind === 'prop') {
      if (!change.property) throw new Error('A prop change needs a prop name.');
      return { kind: 'prop', name: change.property, value, selector: change.selector };
    }
    if (change.kind === 'variant') {
      return { kind: 'prop', name: change.property ?? 'variant', value, selector: change.selector };
    }
    const property = change.property ?? STYLE_PROPERTIES[change.kind];
    if (!property) throw new Error(`Unsupported prototype change kind: ${String(change.kind)}`);
    return { kind: 'style', property, value, selector: change.selector };
  });
}

/* -- Commands -------------------------------------------------------------- */

export async function prototypeComponentContext(
  projectDir: string,
  componentId: string,
): Promise<PrototypeComponentContext> {
  return adaptComponentContext(
    await call<unknown>('prototype_component_context', { projectDir, componentId }),
  );
}

export async function prototypeSearchComponents(
  projectDir: string,
  query: string,
): Promise<PrototypeSearchHit[]> {
  return adaptSearchHits(
    await call<unknown>('prototype_search_components', { projectDir, query }),
  );
}

export async function prototypePlanPatch(
  projectDir: string,
  componentId: string,
  file: string,
  changes: PrototypeChange[],
  expectedHash?: string,
): Promise<PrototypePatchPlan> {
  return adaptPatchPlan(
    await call<unknown>('prototype_plan_patch', {
      projectDir,
      componentId,
      file,
      changes: toWireChanges(changes),
      expectedHash,
    }),
  );
}

export async function prototypeApplyPatch(
  projectDir: string,
  planId: string,
): Promise<PrototypeApplyResult> {
  return adaptApplyResult(await call<unknown>('prototype_apply_patch', { projectDir, planId }));
}

export async function prototypeValidate(
  projectDir: string,
  componentId: string,
): Promise<PrototypeValidation> {
  return adaptValidation(
    await call<unknown>('prototype_validate', { projectDir, componentId }),
  );
}
