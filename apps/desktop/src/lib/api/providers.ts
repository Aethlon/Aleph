import { invoke } from '../transport';

export type ProviderAvailability =
  | 'available'
  | 'models_unavailable'
  | 'invalid_credential'
  | 'network_unavailable';

export type ProviderAvailabilityReason =
  | 'plan_upgrade_required'
  | 'credential_rejected'
  | 'network_error'
  | 'rate_limited'
  | 'service_unavailable';

export interface ProviderInfo {
  provider: string;
  name?: string;
  default_model?: string | null;
  default_base_url?: string | null;
  has_key: boolean;
  base_url: string | null;
  model: string | null;
  thinking_mode?: string | null;
  thinking_level?: string | null;
  availability?: ProviderAvailability;
  availability_reason?: ProviderAvailabilityReason | null;
  availability_checked_at?: number | null;
  availability_message?: string | null;
}

/**
 * Model selection, failover and BYOK use only connected, available rows.
 *
 * A row whose last probe reported an inactive plan is not usable even when an
 * older availability write still says `available`: the plan gate is the more
 * specific fact and must not be masked by a stale success.
 */
export function providerIsUsable(
  info: Pick<ProviderInfo, 'has_key' | 'availability'> & {
    availability_reason?: ProviderInfo['availability_reason'];
  },
): boolean {
  if (!info.has_key) return false;
  if ((info.availability ?? 'available') !== 'available') return false;
  return info.availability_reason !== 'plan_upgrade_required';
}

export const OPENCODE_ZEN_PROVIDER = 'opencode';
export const OPENCODE_GO_PROVIDER = 'opencode-go';
/** Provider docs linked from a row HARU cannot run yet. */
export const OPENCODE_PROVIDER_DOCS_URL = 'https://opencode.ai/docs/providers';

/**
 * Legacy id hint for a free-tier model. The provider's own `free` answer is
 * authoritative (see [`modelPriceState`]); this remains only for a caller with
 * no provider payload. It never excludes, merges or gates a row.
 */
export function isFreeModelId(id: string): boolean {
  return /(^|[-_/])free($|[-_/])/i.test(id);
}

/**
 * What is known about a model's price, from the provider's own answer. The
 * backend sends `free: true` only when every published text price is zero and
 * omits the field when the payload carries no cost information.
 */
export type ModelPriceState = 'free' | 'paid' | 'unknown';

export function modelPriceState(model: {
  /** Any model row; `id` keeps the parameter compatible with model types. */
  id?: string;
  free?: boolean | null;
}): ModelPriceState {
  if (model.free === true) return 'free';
  if (model.free === false) return 'paid';
  return 'unknown';
}

/**
 * Whether the picker should label a model free. Only the provider's own
 * answer counts: an unknown price is not shown as free, and it never hides a
 * model. This is display-only; it never gates selection or dedup.
 */
export function modelLooksFree(model: {
  id?: string;
  free?: boolean | null;
}): boolean {
  return modelPriceState(model) === 'free';
}

/** A model the provider itself marks retired is never offered. */
export function modelIsRetired(model: { deprecated?: boolean }): boolean {
  return model.deprecated === true;
}

/**
 * The offer rule for one row.
 *
 * Free models are not hidden per provider: when both OpenCode providers list
 * the same free id, [`dedupeOpenCodeModels`] keeps one row after the lists are
 * merged. A retired model is always hidden.
 */
export function modelIsOffered(
  _provider: string,
  model: { id: string; deprecated?: boolean },
): boolean {
  return !modelIsRetired(model);
}

export function filterModelsForProvider<T extends { id: string; deprecated?: boolean }>(
  provider: string,
  models: readonly T[],
): T[] {
  return models.filter((model) => modelIsOffered(provider, model));
}

/** One wire API a provider serves for a model, as published by the catalog. */
export interface ProviderModelRoute {
  /** Route id: `chat-completions`, `responses`, `messages`, ... */
  api: string;
  /** Base URL for this API when the provider publishes one per route. */
  base_url?: string;
  /** The native harness can run this route (set by the Rust catalog). */
  supported?: boolean;
  /** Catalog field that carries this model's reasoning/thinking setting. */
  reasoning_field?: string;
}

/**
 * Optional catalog metadata kept verbatim with a model. Every field is
 * optional and opaque here: the picker retains it so a later surface can read
 * it without the frontend having to re-fetch or re-shape the catalog.
 */
export interface ProviderModelMetadata {
  /** Go-plan flags (entitlement, inclusion) as the catalog publishes them. */
  go?: unknown;
  /** Input/output modalities. */
  modalities?: unknown;
  /** Token pricing. */
  cost?: unknown;
  /** Capability flags (tools, reasoning, attachments, ...). */
  capabilities?: unknown;
}

/** Wire APIs the native harness speaks. */
export const SUPPORTED_MODEL_ROUTES = ['chat-completions', 'responses', 'messages'] as const;

export function routeIsSupported(route: ProviderModelRoute): boolean {
  return (
    route.supported ??
    (SUPPORTED_MODEL_ROUTES as readonly string[]).includes(route.api)
  );
}

/**
 * Why a model cannot run, or `undefined` when at least one route is
 * supported. A row with no route metadata stays selectable (older payloads
 * and non-OpenCode providers publish none).
 */
export function unsupportedModelReason(model: {
  routes?: ProviderModelRoute[];
}): string | undefined {
  const routes = model.routes;
  if (!routes || routes.length === 0) return undefined;
  if (routes.some(routeIsSupported)) return undefined;
  const apis = routes.map((route) => route.api).filter(Boolean);
  const served = apis.length > 0 ? apis.join(', ') : 'an unknown API';
  return `Served only over ${served}, which Aleph cannot run yet.`;
}

/**
 * Compact route label for an unsupported model (`generate-content /
 * interactions`), or `undefined` when the model can run. Pickers group
 * unsupported rows by this label so one reason is stated once per group
 * instead of repeated on every row.
 */
export function unsupportedModelRouteLabel(model: {
  routes?: ProviderModelRoute[];
}): string | undefined {
  const routes = model.routes;
  if (!routes || routes.length === 0) return undefined;
  if (routes.some(routeIsSupported)) return undefined;
  const apis = [...new Set(routes.map((route) => route.api).filter(Boolean))];
  return apis.length > 0 ? apis.join(' / ') : 'unknown API';
}

/** One provider row as much as the merge decision needs it. */
export type ProviderUsabilityInfo = Pick<
  ProviderInfo,
  'provider' | 'has_key' | 'availability'
> &
  Partial<Pick<ProviderInfo, 'availability_reason'>>;

/**
 * Zen is usable only when it is connected (`has_key`) and its last probe says
 * it can serve models. This is stricter than the mere presence of a Zen row in
 * a merged catalog: a disconnected or unavailable Zen must not suppress a
 * servable Go row that the user can run through Go today.
 */
export function zenProviderIsUsable(info: ProviderUsabilityInfo): boolean {
  return info.provider === OPENCODE_ZEN_PROVIDER && providerIsUsable(info);
}

/**
 * How callers tell [`dedupeOpenCodeModels`] which providers are usable: the
 * Zen boolean itself (legacy), a provider list, or an options object carrying
 * either. Omitting it preserves the legacy behaviour (a Zen free row already
 * present counts as usable, Go counts as usable).
 */
export type ProviderUsabilityInput =
  | boolean
  | readonly ProviderUsabilityInfo[]
  | { zenUsable?: boolean; providers?: readonly ProviderUsabilityInfo[] };

function resolveZenUsable(
  input: ProviderUsabilityInput | undefined,
  fallback: boolean,
): boolean {
  if (typeof input === 'boolean') return input;
  if (Array.isArray(input)) return input.some(zenProviderIsUsable);
  const options = input as
    | { zenUsable?: boolean; providers?: readonly ProviderUsabilityInfo[] }
    | undefined;
  if (options?.zenUsable !== undefined) return options.zenUsable;
  if (options?.providers) return options.providers.some(zenProviderIsUsable);
  return fallback;
}

/** The row for `provider`, when the caller supplied provider data. */
export function providerUsabilityFor(
  providers: readonly ProviderUsabilityInfo[] | undefined,
  provider: string,
): ProviderUsabilityInfo | undefined {
  return providers?.find(
    (row) => row.provider.trim().toLowerCase() === provider.trim().toLowerCase(),
  );
}

/** One merged row: a provider and the model row it published. */
export interface OpenCodeModelRow {
  provider: string;
  model: { id: string; routes?: ProviderModelRoute[]; free?: boolean | null };
}

/**
 * Merge a free model listed by both OpenCode providers into a single row.
 *
 * Which row survives is decided only from facts the caller has:
 *
 * - authenticated provider data (`has_key` + availability, including the plan
 *   gate),
 * - the wire protocols the provider publishes for that model,
 * - the provider's own `free` answer, and never a guess from the id: a model
 *   with an unknown price is not merged.
 *
 * A row that can actually run wins over one that cannot: a Zen copy served
 * only over an unsupported API must not suppress the servable Go copy. When
 * both can run, Go wins (the user's subscription); when neither can, Zen wins
 * if it is usable, otherwise Go. The dropped provider is reported as `alsoOn`
 * so nothing disappears silently, and ids only one provider lists are always
 * kept as-is.
 */
export function dedupeOpenCodeModels<T extends OpenCodeModelRow>(
  rows: readonly T[],
  usability?: ProviderUsabilityInput,
): (T & { alsoOn?: string })[] {
  const providers = Array.isArray(usability)
    ? (usability as readonly ProviderUsabilityInfo[])
    : (usability as { providers?: readonly ProviderUsabilityInfo[] } | undefined)?.providers;

  const groups = new Map<string, { zen?: T; go?: T }>();
  for (const row of rows) {
    // Only a model the provider itself reports as free is merged. An unknown
    // price keeps both rows: nothing is assumed from the id.
    if (modelPriceState(row.model) !== 'free') continue;
    if (row.provider !== OPENCODE_ZEN_PROVIDER && row.provider !== OPENCODE_GO_PROVIDER) {
      continue;
    }
    const key = row.model.id.toLowerCase();
    const group = groups.get(key) ?? {};
    if (row.provider === OPENCODE_ZEN_PROVIDER) group.zen = row;
    else group.go = row;
    groups.set(key, group);
  }

  const zenUsable = resolveZenUsable(
    usability,
    [...groups.values()].some((group) => group.zen !== undefined),
  );
  const goInfo = providerUsabilityFor(providers, OPENCODE_GO_PROVIDER);
  // Without provider data the Go row is assumed usable: it was published by a
  // connected provider list in the first place.
  const goUsable = goInfo ? providerIsUsable(goInfo) : true;

  const keep = new Map<string, string>();
  for (const [key, group] of groups) {
    if (!group.zen || !group.go) continue;
    const zenRuns = zenUsable && unsupportedModelReason(group.zen.model) === undefined;
    const goRuns = goUsable && unsupportedModelReason(group.go.model) === undefined;
    // Runnable beats unrunnable; when both run, Go wins. When neither runs,
    // keep the usable provider so its reason is the one shown.
    const keepGo = goRuns || (!zenRuns && !zenUsable);
    keep.set(key, keepGo ? OPENCODE_GO_PROVIDER : OPENCODE_ZEN_PROVIDER);
  }
  if (keep.size === 0) return [...rows];

  const out: (T & { alsoOn?: string })[] = [];
  for (const row of rows) {
    const winner = keep.get(row.model.id.toLowerCase());
    // A third provider listing the same id is not part of the merge.
    if (
      !winner ||
      (row.provider !== OPENCODE_ZEN_PROVIDER && row.provider !== OPENCODE_GO_PROVIDER)
    ) {
      out.push(row);
      continue;
    }
    if (row.provider !== winner) continue;
    out.push({
      ...row,
      alsoOn: winner === OPENCODE_ZEN_PROVIDER ? OPENCODE_GO_PROVIDER : OPENCODE_ZEN_PROVIDER,
    });
  }
  return out;
}

export interface ModelDeprecation {
  replacement: string;
  provider?: string;
  model?: string;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readString(record: Record<string, unknown>, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return undefined;
}

function findReplacement(value: unknown, depth = 0): ModelDeprecation | null {
  if (depth > 6) return null;
  const record = asRecord(value);
  if (!record) return null;
  const metadata = asRecord(record.metadata) ?? asRecord(record.meta);
  for (const source of [record, metadata]) {
    if (!source) continue;
    const replacement = readString(
      source,
      'replacement',
      'replacement_model',
      'replacementModel',
      'suggested_model',
    );
    if (replacement) {
      return {
        replacement,
        provider: readString(source, 'replacement_provider', 'replacementProvider', 'provider'),
        model: readString(source, 'model', 'id', 'deprecated_model'),
      };
    }
  }
  for (const key of ['error', 'data', 'body', 'detail', 'details', 'metadata', 'meta']) {
    if (!(key in record)) continue;
    const nested = findReplacement(record[key], depth + 1);
    if (nested) return nested;
  }
  return null;
}

/**
 * Read a `410 ModelDeprecated` payload out of a provider error string.
 *
 * The backend forwards the provider body as text (`... HTTP 410: {json}`), so
 * this parses the embedded object rather than assuming one error shape. It is
 * deliberately tolerant: no replacement means no actionable switch, and the
 * caller keeps its normal error path.
 */
export function parseModelDeprecation(error: string | null | undefined): ModelDeprecation | null {
  if (!error) return null;
  if (!/\b410\b|ModelDeprecated|model[ _-]?deprecated/i.test(error)) return null;

  const start = error.indexOf('{');
  if (start !== -1) {
    const end = error.lastIndexOf('}');
    if (end > start) {
      try {
        const parsed = findReplacement(JSON.parse(error.slice(start, end + 1)));
        if (parsed) return parsed;
      } catch {
        /* not JSON after the status line; fall through to the regex */
      }
    }
  }
  const replacement = error.match(/"replacement"\s*:\s*"([^"]+)"/)?.[1];
  return replacement ? { replacement } : null;
}

export type ModelProviderIssueKind = 'deprecated' | 'go-entitlement';

export interface ModelProviderIssue {
  kind: ModelProviderIssueKind;
  /** Short, user-facing copy. The raw provider body is never shown. */
  text: string;
  replacement?: string;
  replacementProvider?: string;
  /** Optional external action (Go console, billing) rendered beside the copy. */
  href?: string;
  actionLabel?: string;
}

export const OPENCODE_FREE_MODELS_HINT = 'Sign in to OpenCode to use free models';
export const OPENCODE_GO_CONSOLE_URL = 'https://opencode.ai/console/go';
export const OPENCODE_ZEN_CONSOLE_URL = 'https://opencode.ai/console';
export const OPENCODE_GO_ENTITLEMENT_HINT =
  'Use OpenCode Zen for free models, or check your OpenCode Go plan in the Go console.';

/**
 * Go entitlement failures are a plan decision, not a transport hiccup. Keep
 * the three upstream shapes distinct so the user knows whether to fix the
 * subscription, add balance, or wait for a limit window.
 */
function describeGoEntitlement(provider: string, error: string): ModelProviderIssue | null {
  if (provider.trim().toLowerCase() !== OPENCODE_GO_PROVIDER) return null;
  const lower = error.toLowerCase();
  const status = Number(error.match(/\b(402|403|429)\b/)?.[1] ?? 0);
  const inactive =
    /inactive|not included|isn['’]?t included|not entitled|not covered|no active|expired|cancelled/.test(
      lower,
    );
  const plan = /plan|subscription|entitle|upgrade/.test(lower);
  const balance = /balance|credit|payment|insufficient|out of funds/.test(lower);
  const limit = /rate limit|limit|quota|too many requests/.test(lower);

  const action = {
    kind: 'go-entitlement' as const,
    href: OPENCODE_GO_CONSOLE_URL,
    actionLabel: 'Open Go console',
  };
  if (inactive || status === 403) {
    return {
      ...action,
      text: `OpenCode Go is inactive or this model is not in the plan. ${OPENCODE_GO_ENTITLEMENT_HINT}`,
    };
  }
  if (status === 402 || balance) {
    return {
      ...action,
      text: 'OpenCode Go has no remaining balance. Add credits in the Go console, or use OpenCode Zen free models.',
    };
  }
  if (status === 429 || limit) {
    return {
      ...action,
      text: "OpenCode Go's limit for this window is reached. Wait for the reset or manage the plan in the Go console.",
    };
  }
  if (plan) {
    return {
      ...action,
      text: `OpenCode Go did not accept this request for the current plan. ${OPENCODE_GO_ENTITLEMENT_HINT}`,
    };
  }
  return null;
}

/**
 * Turn the provider errors a model list can meaningfully act on into copy
 * plus an action. Everything else stays quiet, as before.
 */
export function describeModelProviderError(
  provider: string,
  error: string | null | undefined,
): ModelProviderIssue | null {
  if (!error) return null;

  const deprecation = parseModelDeprecation(error);
  if (deprecation) {
    return {
      kind: 'deprecated',
      text: `This model was retired. Switch to ${deprecation.replacement}.`,
      replacement: deprecation.replacement,
      // Keep the provider that reported the retirement unless the body names
      // one: a free replacement can live on either OpenCode provider, so the
      // id alone never moves the user to Zen.
      replacementProvider: deprecation.provider ?? provider,
    };
  }

  return describeGoEntitlement(provider, error);
}

const handledCatalogDeprecations = new Set<string>();

/**
 * Decide whether a catalog that still lists a model the provider just reported
 * as retired should be dropped. Keyed by provider and replacement, so the
 * refresh this triggers cannot loop on the same `410`. The caller performs the
 * invalidation (keeping the decision testable and side-effect free).
 */
export function noteModelCatalogError(
  provider: string,
  error: string | null | undefined,
): boolean {
  const deprecation = parseModelDeprecation(error);
  if (!deprecation) return false;
  const key = `${provider.trim().toLowerCase()}:${deprecation.replacement}`;
  if (handledCatalogDeprecations.has(key)) return false;
  handledCatalogDeprecations.add(key);
  return true;
}

export function providerSet(provider: string, apiKey?: string, baseUrl?: string, model?: string): Promise<ProviderInfo> {
  return invoke('provider_set', { provider, apiKey: apiKey ?? null, baseUrl: baseUrl ?? null, model: model ?? null });
}

/** Update only the model/thinking selection; never touches the saved key. */
export function providerSetModel(
  provider: string,
  model: string | undefined,
  thinkingMode?: string,
  thinkingLevel?: string,
): Promise<void> {
  return invoke('provider_set_model', {
    provider,
    model: model ?? null,
    thinkingMode: thinkingMode ?? null,
    thinkingLevel: thinkingLevel ?? null,
  });
}

export function providerGet(provider: string): Promise<ProviderInfo> {
  return invoke('provider_get', { provider });
}

export async function providerList(): Promise<ProviderInfo[]> {
  return (await invoke<ProviderInfo[] | null>('provider_list')) ?? [];
}

/**
 * Fetch one provider's plaintext key from the backend's encrypted store.
 *
 * Exists so the webview can sign BYOK requests without persisting the secret.
 * The key is held in memory only - `stripPersistedSecrets` keeps it out of
 * `localStorage` - so this is fetched once at boot rather than read from disk.
 */
export function providerGetKey(provider: string): Promise<string | null> {
  return invoke('provider_get_key', { provider });
}

export function providerClear(provider: string): Promise<void> {
  return invoke('provider_clear', { provider });
}

export interface ProviderSaveConfigOptions {
  provider: string;
  baseUrl?: string;
  apiKey?: string;
  model?: string;
  thinkingMode?: string;
  thinkingLevel?: string;
}

export function providerSaveConfig(opts: ProviderSaveConfigOptions): Promise<void> {
  return invoke('provider_save_config', {
    provider: opts.provider,
    baseUrl: opts.baseUrl ?? null,
    apiKey: opts.apiKey ?? null,
    model: opts.model ?? null,
    thinkingMode: opts.thinkingMode ?? null,
    thinkingLevel: opts.thinkingLevel ?? null,
  });
}

export interface ProviderModelListResponse {
  models: {
    id: string;
    name?: string;
    context?: number;
    supports_thinking: boolean;
    thinking_levels: string[];
    /** Wire APIs the provider serves for this model (empty = unknown). */
    routes?: ProviderModelRoute[];
    /** Optional catalog metadata, retained verbatim for later surfaces. */
    metadata?: ProviderModelMetadata | null;
    /**
     * The provider's own price answer: true when every published text price
     * is zero, absent when it published no cost information (unknown).
     */
    free?: boolean | null;
    /** The provider marks this model retired; pickers hide it. */
    deprecated?: boolean;
    /** Successor id when the provider's payload names one. */
    replacement?: string;
  }[];
  source: 'live' | 'preset' | 'error' | 'unavailable';
  error?: string | null;
  availability?: ProviderAvailability;
  availability_reason?: ProviderAvailabilityReason | null;
  availability_checked_at?: number | null;
  availability_message?: string | null;
}

const modelWindows = new Map<string, ProviderModelListResponse['models']>();
const windowListeners = new Set<() => void>();
/**
 * One in-flight list request per provider and catalog revision. Several
 * surfaces (model picker, thinking picker, composer) ask at once after a
 * connect/retest; they must share the probe, not repeat it.
 */
const modelListInFlight = new Map<
  string,
  { revision: number; token: object; promise: Promise<ProviderModelListResponse> }
>();
let modelCatalogRevision = 0;

/**
 * Invalidate model discovery after a credential change. Both the shared
 * context-width map and component caches key off this revision, so a connect,
 * retest or disconnect cannot leave a stale catalog or fallback visible.
 */
export function invalidateProviderModelCatalog(provider?: string): void {
  modelCatalogRevision += 1;
  modelListInFlight.clear();
  if (provider) {
    modelWindows.delete(provider.trim().toLowerCase());
  } else {
    modelWindows.clear();
  }
  windowListeners.forEach((listener) => listener());
  if (typeof window !== 'undefined') {
    window.dispatchEvent(
      new CustomEvent('haru:provider-models-invalidated', { detail: { provider } }),
    );
  }
}

export function providerModelCatalogRevision(): number {
  return modelCatalogRevision;
}

export function subscribeToModelWindows(listener: () => void): () => void {
  windowListeners.add(listener);
  return () => { windowListeners.delete(listener); };
}

export function readModelWindow(provider: string, model: string): number | undefined {
  const limit = modelWindows.get(provider.toLowerCase())?.find((row) => row.id.toLowerCase() === model.toLowerCase())?.context;
  return limit && limit > 0 ? limit : undefined;
}

export interface ProviderListModelsOptions {
  /**
   * Ask the backend to re-probe instead of answering from its own cache.
   * Manual refresh sets it; ordinary reads leave it off.
   */
  force?: boolean;
}

export function providerListModels(
  provider: string,
  options?: ProviderListModelsOptions,
): Promise<ProviderModelListResponse> {
  const key = provider.trim().toLowerCase();
  const revision = modelCatalogRevision;
  const force = options?.force === true;
  const hit = modelListInFlight.get(key);
  // A forced read must not join an older probe: it starts its own request and
  // supersedes it. Non-forced callers still share one probe per revision.
  if (!force && hit && hit.revision === revision) return hit.promise;
  const token = {};
  const promise = invoke<ProviderModelListResponse>('provider_list_models', {
    provider,
    force: force ? true : null,
  })
    .then((response) => {
      // A response from a superseded probe or a previous catalog revision
      // must not repopulate the shared window map: that is how stale account
      // or workspace rows came back after an invalidation.
      if (
        response.source !== 'error' &&
        revision === modelCatalogRevision &&
        modelListInFlight.get(key)?.token === token
      ) {
        modelWindows.set(key, response.models);
        windowListeners.forEach((listener) => listener());
      }
      return response;
    })
    .finally(() => {
      if (modelListInFlight.get(key)?.token === token) modelListInFlight.delete(key);
    });
  modelListInFlight.set(key, { revision, token, promise });
  return promise;
}

export interface ProviderTestResult {
  ok: boolean;
  latency_ms: number;
  error?: string | null;
  model_count?: number;
  availability?: ProviderAvailability;
  availability_reason?: ProviderAvailabilityReason | null;
  availability_checked_at?: number | null;
}

export function providerTest(provider: string): Promise<ProviderTestResult> {
  return invoke<ProviderTestResult>('provider_test', { provider });
}

export interface ProviderDetectResult {
  provider: string | null;
  protocol: 'openai' | 'anthropic' | 'unknown';
  ok: boolean;
  latency_ms: number;
  model_count: number;
  models: ProviderModelListResponse['models'];
  error?: string | null;
}

export function providerDetect(baseUrl: string, apiKey?: string): Promise<ProviderDetectResult> {
  return invoke<ProviderDetectResult>('provider_detect', { baseUrl, apiKey: apiKey ?? null });
}

/** One local model server found on loopback (Ollama, LM Studio, llama.cpp). */
export interface LocalProviderDetection {
  provider: string;
  label: string;
  base_url: string;
  latency_ms: number;
  models: ProviderModelListResponse['models'];
}

/** Probe local model servers on this computer and list the models they serve. */
export function providerDiscoverLocal(): Promise<LocalProviderDetection[]> {
  return invoke<LocalProviderDetection[]>('provider_discover_local');
}

export interface ProviderDefaults {
  provider: string;
  name: string;
  base_url: string;
  model: string;
}

/** Catalog defaults for a provider id; the UI never carries its own copy. */
export function providerDefaults(provider: string): Promise<ProviderDefaults> {
  return invoke<ProviderDefaults>('provider_defaults', { provider });
}

/** Where a provider credential already on this computer came from. */
export type ProviderDiscoveryKind =
  | 'env'
  | 'haru_cli'
  | 'opencode_auth'
  | 'opencode_config'
  | 'cli_home';

/**
 * One detected source. Never carries a secret: `source_path` is display-only
 * (`~/.config/opencode/auth.json`, `$OPENAI_API_KEY`) and `reason` is static
 * copy. `usable` is true only when "Use" can import it.
 */
export interface DiscoveredProviderSource {
  id: string;
  provider: string;
  label: string;
  source_kind: ProviderDiscoveryKind;
  source_path: string;
  usable: boolean;
  reason?: string;
}

/** Read-only, bounded scan of existing provider logins on this machine. */
export function providerDiscoverExisting(): Promise<DiscoveredProviderSource[]> {
  return invoke<DiscoveredProviderSource[]>('provider_discover_existing');
}

export interface ProviderImportResult {
  provider: string;
  imported: boolean;
  message: string;
}

/**
 * Import one discovered source into HARU's encrypted provider store. The
 * backend reads the key; the webview only sends the opaque source id.
 */
export function providerImportExisting(sourceId: string): Promise<ProviderImportResult> {
  return invoke<ProviderImportResult>('provider_import_existing', { sourceId });
}
