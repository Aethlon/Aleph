import { invoke } from '../transport';

/**
 * Connectors: typed boundary for the Rust connector service.
 *
 * The backend owns validation, encrypted secret storage, outbound calls and
 * the audit log. Secret values go in through create/update/setSecret and are
 * never returned in a `ConnectorSummary`.
 */

export interface ConnectorConfigField {
  key: string;
  label: string;
  placeholder?: string | null;
  required?: boolean;
  secret?: boolean;
}

export interface ConnectorActionParamInfo {
  key: string;
  description: string;
  required?: boolean;
}

export interface ConnectorActionInfo {
  id: string;
  description: string;
  params?: ConnectorActionParamInfo[];
}

export interface ConnectorKindInfo {
  id: string;
  name: string;
  description: string;
  config_fields: ConnectorConfigField[];
  actions: ConnectorActionInfo[];
}

export interface ConnectorSummary {
  id: string;
  kind: string;
  name: string;
  /** Config is stored as JSON on the backend; accept either wire name. */
  config_json?: unknown;
  config?: unknown;
  enabled: boolean;
  bot_ids: string[];
  /** Every secret field the connector kind defines. */
  secret_fields?: string[];
  /** Field keys that have a stored secret. Never contains secret values. */
  configured_secrets?: string[];
  /** Whether any secret is configured. */
  has_secret?: boolean | Record<string, boolean>;
  has_secrets?: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface ConnectorCreateInput {
  kind: string;
  name: string;
  config?: Record<string, unknown>;
  secrets?: Record<string, string>;
  enabled?: boolean;
  bot_ids?: string[];
}

export interface ConnectorUpdatePatch {
  name?: string;
  config?: Record<string, unknown>;
  enabled?: boolean;
  bot_ids?: string[];
  secrets?: Record<string, string>;
}

export interface ConnectorTestResult {
  connector_id?: string;
  ok: boolean;
  status?: number | null;
  message: string;
  latency_ms?: number | null;
  duration_ms?: number | null;
  details?: unknown;
}

export interface ConnectorCallResult {
  connector_id?: string;
  action?: string;
  ok: boolean;
  status?: number | null;
  body?: unknown;
  data?: unknown;
  truncated?: boolean;
  duration_ms?: number | null;
  error?: string | null;
}

export interface ConnectorCallLog {
  id?: string;
  connector_id?: string;
  action?: string;
  ok?: boolean;
  success?: boolean;
  /** Audit rows use a string outcome; call results use an HTTP status number. */
  status?: string | number | null;
  detail?: string | null;
  error?: string | null;
  params?: unknown;
  params_json?: unknown;
  result_preview?: string | null;
  duration_ms?: number | null;
  latency_ms?: number | null;
  created_at_ms?: number;
  at_ms?: number;
  [key: string]: unknown;
}

function normalizeKind(raw: ConnectorKindInfo): ConnectorKindInfo {
  return {
    id: String(raw.id ?? ''),
    name: raw.name ?? raw.id ?? '',
    description: raw.description ?? '',
    config_fields: Array.isArray(raw.config_fields) ? raw.config_fields : [],
    actions: Array.isArray(raw.actions) ? raw.actions : [],
  };
}

function normalizeSummary(raw: ConnectorSummary): ConnectorSummary {
  const config = raw.config_json ?? raw.config;
  return {
    ...raw,
    config_json: config,
    enabled: raw.enabled !== false,
    bot_ids: Array.isArray(raw.bot_ids) ? raw.bot_ids : [],
    configured_secrets: Array.isArray(raw.configured_secrets)
      ? raw.configured_secrets
      : undefined,
  };
}

export async function connectorKinds(): Promise<ConnectorKindInfo[]> {
  const rows = await invoke<ConnectorKindInfo[] | null>('connector_kinds');
  return (rows ?? []).map(normalizeKind);
}

export async function connectorList(): Promise<ConnectorSummary[]> {
  const rows = await invoke<ConnectorSummary[] | null>('connector_list');
  return (rows ?? []).map(normalizeSummary);
}

export async function connectorCreate(input: ConnectorCreateInput): Promise<ConnectorSummary> {
  const row = await invoke<ConnectorSummary>('connector_create', { input });
  return normalizeSummary(row);
}

export async function connectorUpdate(
  id: string,
  patch: ConnectorUpdatePatch,
): Promise<ConnectorSummary> {
  const row = await invoke<ConnectorSummary>('connector_update', { id, patch });
  return normalizeSummary(row);
}

export function connectorDelete(id: string): Promise<boolean> {
  return invoke<boolean>('connector_delete', { id });
}

export async function connectorSetSecret(
  id: string,
  field: string,
  value: string,
): Promise<ConnectorSummary> {
  const row = await invoke<ConnectorSummary>('connector_set_secret', { id, field, value });
  return normalizeSummary(row);
}

export async function connectorTest(id: string): Promise<ConnectorTestResult> {
  return invoke<ConnectorTestResult>('connector_test', { id });
}

export function connectorCall(
  id: string,
  action: string,
  params?: Record<string, unknown>,
): Promise<ConnectorCallResult> {
  return invoke<ConnectorCallResult>('connector_call', { id, action, params });
}

export async function connectorAuditList(
  connectorId?: string,
  limit?: number,
): Promise<ConnectorCallLog[]> {
  const rows = await invoke<ConnectorCallLog[] | null>('connector_audit_list', {
    connectorId,
    limit,
  });
  return rows ?? [];
}
