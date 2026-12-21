import type { EvoEpisode, EvoStrategy } from './api';
import { createCloudTransport } from '../../lib/transport/cloud';

const { invoke } = createCloudTransport();

/**
 * Bidirectional EVO cloud bridge.
 *
 * - Up: sanitized execution episodes, events and failure patterns (opt-in only;
 *   never source code, prompts, paths, credentials or raw memory).
 * - Down: signed strategy registry (promoted + limited rollouts), manifest
 *   checks, strategy feedback and telemetry deletion.
 *
 * Everything is queued locally with offline buffering and exponential backoff
 * so HARU stays fully functional when Aleph Cloud is unreachable.
 */

export const EVO_CLOUD_PREFS_KEY = 'haru:evo:cloud-v1';
const CLOUD_STRATEGIES_KEY = 'haru:evo:cloud-strategies-v1';
const MAX_QUEUE = 20;
const MAX_UPLOADED_KEYS = 2000;

export type EvoCloudEpisodePayload = {
  episodeKey: string;
  taskType: string;
  complexity?: 'low' | 'medium' | 'high' | null;
  language?: string | null;
  projectSize?: 'small' | 'medium' | 'large' | null;
  agentMode?: string | null;
  model?: string | null;
  provider?: string | null;
  strategyKey?: string | null;
  strategyVersion?: number | null;
  turns: number;
  toolCalls: number;
  failedTools: number;
  retries: number;
  contextCompactions: number;
  tokens: number;
  costUsd: number;
  durationMs: number;
  filesChanged: number;
  verification?: string | null;
  userCorrections: number;
  satisfaction?: 'positive' | 'negative' | null;
  outcome: 'verified' | 'failed' | 'partial' | 'cancelled' | 'abandoned' | 'unknown';
  score?: number | null;
  haruVersion?: string;
  os?: string;
  arch?: string;
  hardwareBucket?: string;
  featureUsage: Record<string, number>;
  metrics: Record<string, number | string | boolean | null>;
  occurredAt?: string;
};

export type EvoCloudEventPayload = {
  episodeKey?: string | null;
  kind:
    | 'tool_failure'
    | 'retry'
    | 'context_compaction'
    | 'recovery'
    | 'strategy_used'
    | 'verification'
    | 'feedback'
    | 'session';
  category?: string | null;
  payload: Record<string, number | string | boolean | null>;
  occurredAt?: string;
};

export type EvoCloudFailurePattern = {
  fingerprint: string;
  category: 'tool' | 'context' | 'model' | 'verification' | 'planning' | 'environment' | 'other';
  title: string;
  detail?: string | null;
  severity: number;
  occurrences: number;
  occurredAt?: string;
};

export type EvoCloudBatchPayload = {
  installationId: string;
  pseudonymousId: string;
  haruVersion: string;
  os: string;
  arch: string;
  hardwareBucket: string;
  consentCloud: boolean;
  consentDiagnostics: boolean;
  batchId: string;
  episodes: EvoCloudEpisodePayload[];
  events: EvoCloudEventPayload[];
  failurePatterns: EvoCloudFailurePattern[];
};

export type EvoCloudQueueItem = {
  batchId: string;
  payload: EvoCloudBatchPayload;
  createdAtMs: number;
  attempts: number;
  nextAttemptAtMs: number;
};

export type EvoCloudPrefs = {
  cloudTelemetry: boolean;
  diagnostics: boolean;
  installationId: string;
  pseudonymousId: string;
  haruVersion: string;
  os: string;
  arch: string;
  hardwareBucket: string;
  lastSyncAtMs: number;
  lastManifestVersion: number;
  lastError: string | null;
  uploadedKeys: string[];
  queue: EvoCloudQueueItem[];
};

export type EvoCloudManifest = {
  version: number;
  count: number;
  etag: string;
  updatedAt: string | null;
};

export type EvoCloudStrategy = {
  strategyKey: string;
  name: string;
  description: string;
  guidance: string;
  lessons: unknown[];
  genome: Record<string, unknown>;
  version: number;
  generation: number;
  status: string;
  score: number;
  trials: number;
  wins: number;
  minHaruVersion: string | null;
  platforms: string[];
  changeNote: string | null;
  publishedAt: string | null;
  updatedAt: string | null;
  signature: string;
};

export type EvoCloudFeedbackItem = {
  strategyKey: string;
  strategyVersion?: number | null;
  outcome: 'verified' | 'failed' | 'partial' | 'cancelled' | 'abandoned' | 'unknown';
  success: boolean;
  verified: boolean;
  tokens: number;
  durationMs: number;
  errorRate: number;
  metrics: Record<string, number | string | boolean | null>;
};

function randomId(prefix: string): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return `${prefix}-${crypto.randomUUID()}`;
    }
  } catch {
    /* fall through */
  }
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
}

function detectOs(): string {
  if (typeof navigator === 'undefined') return 'unknown';
  const ua = `${navigator.platform || ''} ${navigator.userAgent || ''}`.toLowerCase();
  if (ua.includes('win')) return 'windows';
  if (ua.includes('mac')) return 'macos';
  if (ua.includes('linux')) return 'linux';
  return 'unknown';
}

function detectArch(): string {
  if (typeof navigator === 'undefined') return 'unknown';
  const ua = (navigator.userAgent || '').toLowerCase();
  if (ua.includes('arm64') || ua.includes('aarch64')) return 'arm64';
  return 'x86_64';
}

function detectHardwareBucket(): string {
  const cores =
    typeof navigator !== 'undefined' && typeof navigator.hardwareConcurrency === 'number'
      ? navigator.hardwareConcurrency
      : 0;
  if (cores <= 4) return 'low';
  if (cores <= 8) return 'mid';
  return 'high';
}

function defaultPrefs(): EvoCloudPrefs {
  return {
    cloudTelemetry: false,
    diagnostics: false,
    installationId: randomId('inst'),
    pseudonymousId: randomId('anon'),
    haruVersion: 'desktop',
    os: detectOs(),
    arch: detectArch(),
    hardwareBucket: detectHardwareBucket(),
    lastSyncAtMs: 0,
    lastManifestVersion: 0,
    lastError: null,
    uploadedKeys: [],
    queue: [],
  };
}

export function readEvoCloudPrefs(): EvoCloudPrefs {
  const fallback = defaultPrefs();
  try {
    const raw = localStorage.getItem(EVO_CLOUD_PREFS_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<EvoCloudPrefs> | null;
    if (!parsed || typeof parsed !== 'object') return fallback;
    return {
      cloudTelemetry: parsed.cloudTelemetry === true,
      diagnostics: parsed.diagnostics === true,
      installationId:
        typeof parsed.installationId === 'string' && parsed.installationId.length >= 8
          ? parsed.installationId
          : fallback.installationId,
      pseudonymousId:
        typeof parsed.pseudonymousId === 'string' && parsed.pseudonymousId.length > 0
          ? parsed.pseudonymousId
          : fallback.pseudonymousId,
      haruVersion:
        typeof parsed.haruVersion === 'string' && parsed.haruVersion ? parsed.haruVersion : fallback.haruVersion,
      os: typeof parsed.os === 'string' && parsed.os ? parsed.os : fallback.os,
      arch: typeof parsed.arch === 'string' && parsed.arch ? parsed.arch : fallback.arch,
      hardwareBucket:
        typeof parsed.hardwareBucket === 'string' && parsed.hardwareBucket
          ? parsed.hardwareBucket
          : fallback.hardwareBucket,
      lastSyncAtMs: Number.isFinite(parsed.lastSyncAtMs) ? Number(parsed.lastSyncAtMs) : 0,
      lastManifestVersion: Number.isFinite(parsed.lastManifestVersion)
        ? Number(parsed.lastManifestVersion)
        : 0,
      lastError: typeof parsed.lastError === 'string' ? parsed.lastError : null,
      uploadedKeys: Array.isArray(parsed.uploadedKeys)
        ? parsed.uploadedKeys.filter((key): key is string => typeof key === 'string')
        : [],
      queue: Array.isArray(parsed.queue)
        ? (parsed.queue as EvoCloudQueueItem[]).filter(
            (item) => item && typeof item.batchId === 'string' && item.payload,
          )
        : [],
    };
  } catch {
    return fallback;
  }
}

export function writeEvoCloudPrefs(prefs: EvoCloudPrefs): void {
  try {
    localStorage.setItem(EVO_CLOUD_PREFS_KEY, JSON.stringify(prefs));
  } catch {
    /* storage is optional */
  }
}

/**
 * Update consent. Withdrawing cloud telemetry immediately discards pending
 * uploads and stops any further sync, matching the Terms & Conditions.
 */
export function setEvoCloudConsent(patch: {
  cloudTelemetry?: boolean;
  diagnostics?: boolean;
}): EvoCloudPrefs {
  const prefs = readEvoCloudPrefs();
  if (patch.cloudTelemetry !== undefined) {
    prefs.cloudTelemetry = patch.cloudTelemetry;
    if (!patch.cloudTelemetry) prefs.queue = [];
  }
  if (patch.diagnostics !== undefined) prefs.diagnostics = patch.diagnostics;
  writeEvoCloudPrefs(prefs);
  return prefs;
}

export function readCloudStrategies(): EvoCloudStrategy[] {
  try {
    const raw = localStorage.getItem(CLOUD_STRATEGIES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed) ? (parsed as EvoCloudStrategy[]) : [];
  } catch {
    return [];
  }
}

function writeCloudStrategies(strategies: EvoCloudStrategy[]): void {
  try {
    localStorage.setItem(CLOUD_STRATEGIES_KEY, JSON.stringify(strategies));
  } catch {
    /* storage is optional */
  }
}

function cleanText(value: string, max: number): string {
  return value.replace(/\s+/g, ' ').trim().slice(0, max);
}

/** Coarse, non-sensitive task category derived locally from the episode shape. */
export function classifyTaskType(episode: EvoEpisode): string {
  const evidence = `${episode.evidence || ''} ${episode.goal || ''}`.toLowerCase();
  if (/refactor|rename|restructure/.test(evidence)) return 'refactor';
  if (/test|spec|coverage|vitest|jest|pytest/.test(evidence)) return 'testing';
  if (/review|audit|inspect/.test(evidence)) return 'review';
  if (/fix|bug|error|crash|failing|regression/.test(evidence)) return 'bug_fix';
  if (/docs|readme|documentation/.test(evidence)) return 'docs';
  if (episode.files_changed > 0) return 'code_change';
  if (episode.tool_calls > 0) return 'analysis';
  return 'general';
}

function mapOutcome(episode: EvoEpisode): EvoCloudEpisodePayload['outcome'] {
  switch (episode.outcome) {
    case 'verified_success':
      return 'verified';
    case 'false_completion':
      return 'failed';
    case 'user_corrected':
      return 'partial';
    default:
      if (episode.verified) return 'verified';
      if (episode.success) return 'partial';
      return 'failed';
  }
}

/** Convert a local EVO episode into the sanitized cloud schema. */
export function toCloudEpisode(
  episode: EvoEpisode,
  strategy: EvoStrategy | undefined,
  prefs: EvoCloudPrefs,
): EvoCloudEpisodePayload {
  const taskType = classifyTaskType(episode);
  const outcome = mapOutcome(episode);
  const complexity: 'low' | 'medium' | 'high' =
    episode.tool_calls > 20 || episode.files_changed > 8
      ? 'high'
      : episode.tool_calls > 6 || episode.files_changed > 2
        ? 'medium'
        : 'low';
  const satisfaction: 'positive' | 'negative' | null =
    episode.outcome === 'verified_success'
      ? 'positive'
      : episode.outcome === 'user_corrected' || episode.outcome === 'false_completion'
        ? 'negative'
        : null;
  return {
    episodeKey: episode.id,
    taskType,
    complexity,
    language: null,
    projectSize: null,
    agentMode: 'desktop',
    model: strategy?.genome?.model_routing?.default_model ?? null,
    provider: null,
    strategyKey: strategy ? cleanText(strategy.name, 80) : null,
    strategyVersion: strategy?.version ?? null,
    turns: 0,
    toolCalls: Math.max(0, Number(episode.tool_calls) || 0),
    failedTools: episode.had_error ? 1 : 0,
    retries: episode.had_error ? 1 : 0,
    contextCompactions: 0,
    tokens: 0,
    costUsd: 0,
    durationMs: Math.max(0, Number(episode.duration_ms) || 0),
    filesChanged: Math.max(0, Number(episode.files_changed) || 0),
    verification: episode.verified ? 'passed' : episode.had_error ? 'failed' : 'skipped',
    userCorrections: episode.outcome === 'user_corrected' ? 1 : 0,
    satisfaction,
    outcome,
    score: episode.verified ? 1 : episode.success ? 0.6 : 0.1,
    haruVersion: prefs.haruVersion,
    os: prefs.os,
    arch: prefs.arch,
    hardwareBucket: prefs.hardwareBucket,
    featureUsage: {
      tool_calls: Math.max(0, Number(episode.tool_calls) || 0),
      files_changed: Math.max(0, Number(episode.files_changed) || 0),
      verified_runs: episode.verified ? 1 : 0,
      errors: episode.had_error ? 1 : 0,
    },
    metrics: {
      validated: Boolean(episode.validated),
      success: Boolean(episode.success),
      verified: Boolean(episode.verified),
      had_error: Boolean(episode.had_error),
    },
    occurredAt: new Date(
      Number.isFinite(episode.created_at_ms) && episode.created_at_ms > 0
        ? episode.created_at_ms
        : Date.now(),
    ).toISOString(),
  };
}

/**
 * Build the sanitized batch payload for local episodes that were not uploaded
 * yet. This is also what the Privacy preview shows verbatim.
 */
export function buildEvoCloudBatch(
  episodes: EvoEpisode[],
  strategies: EvoStrategy[],
  prefs: EvoCloudPrefs,
): EvoCloudBatchPayload | null {
  const uploaded = new Set(prefs.uploadedKeys);
  const byId = new Map(strategies.map((strategy) => [strategy.id, strategy]));
  const fresh = episodes
    .filter((episode) => episode && typeof episode.id === 'string' && !uploaded.has(episode.id))
    .slice(0, 100);
  if (fresh.length === 0) return null;
  const strategyById = byId;
  const cloudEpisodes = fresh.map((episode) =>
    toCloudEpisode(episode, strategyById.get(episode.strategy_id), prefs),
  );
  const events: EvoCloudEventPayload[] = fresh.map((episode, index) => {
    const payload = cloudEpisodes[index];
    const kind: EvoCloudEventPayload['kind'] = episode.had_error
      ? 'tool_failure'
      : episode.outcome === 'user_corrected' || episode.outcome === 'false_completion'
        ? 'feedback'
        : episode.verified
          ? 'verification'
          : 'session';
    return {
      episodeKey: episode.id,
      kind,
      category: payload.taskType,
      payload: {
        verified: Boolean(episode.verified),
        success: Boolean(episode.success),
        duration_ms: Math.max(0, Number(episode.duration_ms) || 0),
        tool_calls: Math.max(0, Number(episode.tool_calls) || 0),
      },
      occurredAt: payload.occurredAt,
    };
  });

  // Aggregate failure patterns locally — only coarse categories leave the device.
  const patterns = new Map<string, EvoCloudFailurePattern>();
  for (const episode of fresh) {
    const taskType = classifyTaskType(episode);
    let category: EvoCloudFailurePattern['category'] | null = null;
    let title = '';
    let severity = 2;
    if (episode.outcome === 'false_completion') {
      category = 'verification';
      title = `False completion on ${taskType.replace(/_/g, ' ')} tasks`;
      severity = 4;
    } else if (episode.outcome === 'user_corrected') {
      category = 'planning';
      title = `User corrections on ${taskType.replace(/_/g, ' ')} tasks`;
      severity = 3;
    } else if (episode.had_error) {
      category = 'tool';
      title = `Tool errors during ${taskType.replace(/_/g, ' ')} tasks`;
      severity = 2;
    }
    if (!category) continue;
    const fingerprint = `desktop:${category}:${taskType}`;
    const existing = patterns.get(fingerprint);
    if (existing) {
      existing.occurrences += 1;
    } else {
      patterns.set(fingerprint, {
        fingerprint,
        category,
        title,
        detail: null,
        severity,
        occurrences: 1,
        occurredAt: new Date(
          Number.isFinite(episode.created_at_ms) && episode.created_at_ms > 0
            ? episode.created_at_ms
            : Date.now(),
        ).toISOString(),
      });
    }
  }

  return {
    installationId: prefs.installationId,
    pseudonymousId: prefs.pseudonymousId,
    haruVersion: prefs.haruVersion,
    os: prefs.os,
    arch: prefs.arch,
    hardwareBucket: prefs.hardwareBucket,
    consentCloud: true,
    consentDiagnostics: prefs.diagnostics,
    batchId: randomId('batch'),
    episodes: cloudEpisodes,
    events,
    failurePatterns: Array.from(patterns.values()),
  };
}

/** Build the delayed outcome evidence payload for locally corrected episodes. */
export function buildEvoOutcomesPayload(
  episodes: EvoEpisode[],
  prefs: EvoCloudPrefs,
): { installationId: string; outcomes: Array<Record<string, unknown>> } | null {
  const uploaded = new Set(prefs.uploadedKeys);
  const rows = episodes
    .filter(
      (episode) =>
        episode &&
        uploaded.has(episode.id) &&
        (episode.outcome === 'user_corrected' || episode.outcome === 'false_completion'),
    )
    .slice(0, 50)
    .map((episode) => ({
      episodeKey: episode.id,
      outcome: mapOutcome(episode),
      verification: episode.verified ? 'passed' : 'failed',
      userCorrections: episode.outcome === 'user_corrected' ? 1 : 0,
      satisfaction: episode.outcome === 'user_corrected' ? 'negative' : null,
    }));
  if (rows.length === 0) return null;
  return { installationId: prefs.installationId, outcomes: rows };
}

export type EvoCloudSyncResult = {
  uploaded: number;
  duplicates: number;
  queued: number;
  manifest: EvoCloudManifest | null;
  cloudStrategies: EvoCloudStrategy[];
  error: string | null;
};

/** Refresh the app version once so release tracking is accurate. */
export async function refreshEvoCloudVersion(): Promise<EvoCloudPrefs> {
  const prefs = readEvoCloudPrefs();
  if (prefs.haruVersion !== 'desktop' && prefs.haruVersion !== '0.1.0') return prefs;
  try {
    const mod = await import('@tauri-apps/api/app');
    const version = await mod.getVersion();
    if (typeof version === 'string' && version.trim()) {
      prefs.haruVersion = version.trim();
      writeEvoCloudPrefs(prefs);
    }
  } catch {
    /* outside Tauri or app API unavailable */
  }
  return prefs;
}

/**
 * Push pending episodes to Aleph Cloud and pull the strategy registry.
 * Runs only with explicit cloud telemetry consent. Failures keep the batch in
 * the local queue with exponential backoff (30s, 60s, 120s … capped at 15m).
 */
export async function syncEvoCloud(
  episodes: EvoEpisode[],
  strategies: EvoStrategy[],
  options: { force?: boolean } = {},
): Promise<EvoCloudSyncResult> {
  const prefs = await refreshEvoCloudVersion();
  if (!prefs.cloudTelemetry) {
    return {
      uploaded: 0,
      duplicates: 0,
      queued: 0,
      manifest: null,
      cloudStrategies: readCloudStrategies(),
      error: 'Cloud telemetry is off. Enable it in EVO → Privacy to sync.',
    };
  }

  // Enqueue a fresh sanitized batch if there is new local activity.
  const batch = buildEvoCloudBatch(episodes, strategies, prefs);
  if (batch) {
    prefs.queue.push({
      batchId: batch.batchId,
      payload: batch,
      createdAtMs: Date.now(),
      attempts: 0,
      nextAttemptAtMs: 0,
    });
    if (prefs.queue.length > MAX_QUEUE) prefs.queue = prefs.queue.slice(-MAX_QUEUE);
    writeEvoCloudPrefs(prefs);
  }

  let uploaded = 0;
  let duplicates = 0;
  let manifest: EvoCloudManifest | null = null;
  let error: string | null = null;
  const now = Date.now();

  // Drain the queue in order; stop at the first transient failure.
  const remaining: EvoCloudQueueItem[] = [];
  for (const item of prefs.queue) {
    if (!options.force && item.nextAttemptAtMs > now) {
      remaining.push(item);
      continue;
    }
    if (error) {
      remaining.push(item);
      continue;
    }
    try {
      const result = await invoke<{
        ok?: boolean;
        accepted?: number;
        duplicates?: number;
        manifest?: EvoCloudManifest;
      }>('evo_telemetry_batch', { payload: item.payload });
      uploaded += Number(result?.accepted) || 0;
      duplicates += Number(result?.duplicates) || 0;
      if (result?.manifest) manifest = result.manifest;
      for (const episode of item.payload.episodes) prefs.uploadedKeys.push(episode.episodeKey);
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause);
      const attempts = item.attempts + 1;
      remaining.push({
        ...item,
        attempts,
        nextAttemptAtMs: Date.now() + Math.min(15 * 60_000, 30_000 * 2 ** Math.min(attempts - 1, 5)),
      });
    }
  }
  prefs.queue = remaining;
  if (prefs.uploadedKeys.length > MAX_UPLOADED_KEYS) {
    prefs.uploadedKeys = prefs.uploadedKeys.slice(-MAX_UPLOADED_KEYS);
  }

  // Delayed outcome evidence for previously uploaded, corrected episodes.
  if (!error) {
    const outcomes = buildEvoOutcomesPayload(episodes, prefs);
    if (outcomes) {
      try {
        await invoke('evo_outcome_submit', { payload: outcomes });
      } catch {
        /* outcomes are best-effort; next sync retries */
      }
    }
  }

  // Pull the registry manifest + strategies (works even if upload failed).
  try {
    const manifestResponse = await invoke<{ manifest?: EvoCloudManifest }>('evo_manifest_fetch');
    const remoteManifest = manifestResponse?.manifest ?? null;
    if (remoteManifest) {
      manifest = remoteManifest;
      const cached = readCloudStrategies();
      const stale = remoteManifest.version !== prefs.lastManifestVersion || cached.length === 0;
      if (stale || options.force) {
        const strategyResponse = await invoke<{ strategies?: EvoCloudStrategy[] }>(
          'evo_strategies_fetch',
        );
        const list = Array.isArray(strategyResponse?.strategies)
          ? strategyResponse.strategies
          : [];
        writeCloudStrategies(list);
        prefs.lastManifestVersion = remoteManifest.version;
      }
    }
  } catch (cause) {
    if (!error) error = cause instanceof Error ? cause.message : String(cause);
  }

  prefs.lastSyncAtMs = Date.now();
  prefs.lastError = error;
  writeEvoCloudPrefs(prefs);

  return {
    uploaded,
    duplicates,
    queued: prefs.queue.length,
    manifest,
    cloudStrategies: readCloudStrategies(),
    error,
  };
}

/** Report how a downloaded cloud strategy performed on this installation. */
export async function submitEvoCloudFeedback(
  items: EvoCloudFeedbackItem[],
): Promise<{ accepted: number; rolledBack: string[] }> {
  const prefs = readEvoCloudPrefs();
  if (!prefs.cloudTelemetry) throw new Error('Enable cloud telemetry before sending feedback.');
  if (items.length === 0) return { accepted: 0, rolledBack: [] };
  const result = await invoke<{ accepted?: number; rolledBack?: string[] }>(
    'evo_feedback_submit',
    {
      payload: { installationId: prefs.installationId, feedback: items },
    },
  );
  return {
    accepted: Number(result?.accepted) || 0,
    rolledBack: Array.isArray(result?.rolledBack) ? result.rolledBack : [],
  };
}

/** Build feedback items from local episodes for a cloud strategy. */
export function buildFeedbackForCloudStrategy(
  strategy: EvoCloudStrategy,
  episodes: EvoEpisode[],
  localStrategies: EvoStrategy[],
): EvoCloudFeedbackItem | null {
  if (episodes.length === 0) return null;
  const verified = episodes.filter((episode) => episode.verified).length;
  const failed = episodes.filter(
    (episode) => episode.outcome === 'false_completion' || (!episode.success && !episode.verified),
  ).length;
  const totalDuration = episodes.reduce((sum, episode) => sum + (Number(episode.duration_ms) || 0), 0);
  const totalTools = episodes.reduce((sum, episode) => sum + (Number(episode.tool_calls) || 0), 0);
  const errored = episodes.filter((episode) => episode.had_error).length;
  const verifiedRate = verified / episodes.length;
  const localMatch = localStrategies.find(
    (local) => local.name.trim().toLowerCase() === strategy.name.trim().toLowerCase(),
  );
  return {
    strategyKey: strategy.strategyKey,
    strategyVersion: strategy.version,
    outcome: verifiedRate >= 0.7 ? 'verified' : failed > verified ? 'failed' : 'partial',
    success: verifiedRate >= 0.5,
    verified: verifiedRate >= 0.7,
    tokens: 0,
    durationMs: Math.round(totalDuration / episodes.length),
    errorRate: Math.min(1, errored / Math.max(1, episodes.length)),
    metrics: {
      local_match: Boolean(localMatch),
      verified_rate: Number(verifiedRate.toFixed(3)),
      tool_calls: totalTools,
      episodes: episodes.length,
    },
  };
}

/** Delete all cloud telemetry for this account and discard local cloud caches. */
export async function deleteEvoCloudTelemetry(): Promise<{ deleted: number }> {
  const result = await invoke<{ deleted?: number }>('evo_telemetry_delete');
  const prefs = readEvoCloudPrefs();
  prefs.queue = [];
  prefs.uploadedKeys = [];
  prefs.lastManifestVersion = 0;
  prefs.lastError = null;
  writeEvoCloudPrefs(prefs);
  try {
    localStorage.removeItem(CLOUD_STRATEGIES_KEY);
  } catch {
    /* storage is optional */
  }
  return { deleted: Number(result?.deleted) || 0 };
}
