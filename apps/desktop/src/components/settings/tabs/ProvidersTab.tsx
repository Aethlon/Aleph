import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  MagnifyingGlassIcon as Search01Icon,
  TrashIcon as Delete02Icon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { useStore, type AppSlice } from '../../../store';
import SecureInput from '../../SecureInput';
import { Loader } from '../../../packages/motion/primitives/Loader';
import {
  invalidateProviderModelCatalog,
  providerClear,
  providerDetect,
  providerGet,
  providerList,
  providerSaveConfig,
  providerTest,
  type ProviderDetectResult,
  type ProviderInfo,
} from '../../../lib/api/providers';
import { providerAuthLogout } from '../../../lib/api/providerAuth';
import { cached, invalidateCache } from '../../../lib/api/cache';
import ProviderAccountCard from '../ProviderAccountCard';
import { ProviderMark } from '../ProviderMark';
import {
  describeProviderStatus,
  isProviderUsable,
  type ProviderStatus,
} from '../providerStatus';
import { friendlyProviderError, errorText as errText } from '../../../packages/settings/shared';
import './providers.css';

const CACHE_TTL = 30_000;

interface ProviderChoice {
  id: string;
  label: string;
  description: string;
}

const FEATURED: ProviderChoice[] = [
  {
    id: 'openai',
    label: 'OpenAI',
    description: 'Connect an OpenAI Platform API key. This is separate from a ChatGPT subscription.',
  },
  {
    id: 'opencode',
    label: 'OpenCode',
    description: 'Sign in with the OpenCode account used by OpenCode Desktop. No API key is copied or shown.',
  },
  {
    id: 'opencode-go',
    label: 'OpenCode Go',
    description: 'Sign in with your OpenCode account (OAuth), or connect a Go personal API key.',
  },
  {
    id: 'commandcode',
    label: 'Command Code',
    description:
      'Create a Provider API key in Command Code Studio. Provider API access is separate from Go plan usage.',
  },
  {
    id: 'kimi-code',
    label: 'Kimi Code',
    description: 'Use a Kimi Code key from kimi.com/code. It is separate from a Moonshot platform API key.',
  },
  {
    id: 'fireworks',
    label: 'Fireworks AI',
    description: 'Connect a Fireworks API key (fw_…) for open models and Nexus Auto routing.',
  },
  {
    id: 'glm-coding',
    label: 'GLM Coding Plan',
    description: 'Use a Z.AI key with an active GLM Coding Plan. It is separate from the general API endpoint.',
  },
  {
    id: 'github-copilot',
    label: 'GitHub Copilot',
    description: 'Use a fine-grained GitHub token with the Copilot Requests permission. Classic ghp_ tokens are not supported.',
  },
  {
    id: 'custom',
    label: 'Any API',
    description: 'Connect an OpenAI-compatible or Anthropic-compatible endpoint with its own key.',
  },
];

const AUTH_DRIVER_PROVIDERS = new Set([
  'openai',
  'opencode',
  'opencode-go',
  'commandcode',
  'kimi-code',
  'fireworks',
  'glm-coding',
  'github-copilot',
]);

function choiceFor(provider: string, row?: ProviderInfo): ProviderChoice {
  const featured = FEATURED.find((choice) => choice.id === provider);
  if (featured) {
    const savedName = row?.name?.trim();
    return savedName ? { ...featured, label: savedName } : featured;
  }
  return {
    id: provider,
    label: row?.name ?? provider,
    description: 'A saved provider connection.',
  };
}

function StatusDot({ status }: { status: ProviderStatus }) {
  return (
    <span
      aria-hidden
      className="haru-provider-status-dot"
      data-tone={status.tone}
      title={status.label}
    />
  );
}

/** A short, readable status for the selector; the detail pane keeps the full label. */
function selectorStatus(status: ProviderStatus): string {
  if (status.kind === 'available') return 'Ready';
  if (status.kind === 'not_connected') return 'Not connected';
  if (status.kind === 'invalid_credential') return 'Key rejected';
  return 'Needs attention';
}

function matchesQuery(query: string, ...values: (string | undefined)[]): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return values.some((value) => value?.toLowerCase().includes(needle));
}

function AnyApiForm({
  onConnected,
}: {
  onConnected: (provider: string, model: string) => void;
}) {
  const [baseUrl, setBaseUrl] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [detected, setDetected] = useState<ProviderDetectResult | null>(null);

  const connect = async () => {
    if (busy || !baseUrl.trim()) return;
    setBusy(true);
    setError(null);
    setDetected(null);
    try {
      const result = await providerDetect(baseUrl.trim(), apiKey.trim() || undefined);
      setDetected(result);
      if (!result.ok && result.models.length === 0) {
        setError(friendlyProviderError(result.error || 'The endpoint did not answer with a model list.'));
        return;
      }
      const provider = result.provider ?? 'custom';
      const model = result.models[0]?.id ?? '';
      await providerSaveConfig({
        provider,
        baseUrl: baseUrl.trim(),
        apiKey: apiKey.trim() || undefined,
        model: model || undefined,
      });
      onConnected(provider, model);
    } catch (cause) {
      setError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="haru-provider-any-form">
      <p>
        Any OpenAI-compatible or Anthropic-compatible endpoint. The key is validated with the
        provider&apos;s <code>/models</code> endpoint before anything is saved.
      </p>
      <input
        value={baseUrl}
        onChange={(event) => setBaseUrl(event.target.value)}
        placeholder="https://api.example.com/v1"
        aria-label="API base URL"
        spellCheck={false}
      />
      <SecureInput
        label="API key"
        accentColor="var(--text-main)"
        value={apiKey}
        placeholder="sk-…"
        autoComplete="off"
        spellCheck={false}
        onChange={(event) => setApiKey(event.target.value)}
      />
      {detected && (
        <div className="haru-provider-any-result" data-ok={detected.ok}>
          {detected.ok
            ? `${detected.models.length} models found · ${detected.protocol}`
            : detected.error || 'Endpoint reachable, but no model list was returned.'}
        </div>
      )}
      {error && <div className="haru-provider-error" role="alert">{error}</div>}
      <div className="haru-provider-actions">
        <button
          type="button"
          className="haru-provider-action primary"
          disabled={busy || !baseUrl.trim()}
          onClick={() => void connect()}
        >
          {busy ? <Loader size={3} gap={2} /> : <PhosphorIcon icon={CheckmarkCircle01Icon} size={12} strokeWidth={1.8} color="currentColor" />}
          {busy ? 'checking' : 'validate & connect'}
        </button>
      </div>
    </div>
  );
}

function ConnectedProviderDetail({
  provider,
  row,
  status,
  testing,
  onTest,
  onDisconnect,
}: {
  provider: string;
  row: ProviderInfo;
  status: ProviderStatus;
  testing: boolean;
  onTest: () => void;
  onDisconnect: () => void;
}) {
  const choice = choiceFor(provider, row);
  const primaryLabel = status.kind === 'available' ? 'Test' : 'Retest';
  return (
    <>
      <div className="haru-provider-detail-section">
        {status.actions.length > 0 && (
          <div className="haru-provider-links">
            {status.actions.map((action) => (
              <button
                key={action.href}
                type="button"
                onClick={() => void openUrl(action.href).catch(() => {})}
              >
                {action.label}
                <PhosphorIcon icon={ArrowUpRight01Icon} size={10} strokeWidth={1.8} color="currentColor" />
              </button>
            ))}
          </div>
        )}

        <dl className="haru-provider-meta">
          <div>
            <dt>model</dt>
            <dd>{row.model || 'not selected'}</dd>
          </div>
          <div>
            <dt>endpoint</dt>
            <dd title={row.base_url ?? ''}>{row.base_url || 'default'}</dd>
          </div>
        </dl>

        <div className="haru-provider-actions">
          <button
            type="button"
            className="haru-provider-action primary"
            disabled={testing}
            onClick={onTest}
            data-testid={`provider-test-${provider}`}
          >
            {testing ? <Loader size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.7} color="currentColor" />}
            {testing ? 'checking…' : primaryLabel}
          </button>
          <button
            type="button"
            className="haru-provider-action"
            onClick={onDisconnect}
            data-testid={`provider-disconnect-${provider}`}
          >
            <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.7} color="currentColor" />
            Disconnect
          </button>
        </div>
      </div>

      <p className="haru-provider-note">
        {status.kind === 'available'
          ? `${choice.label} is available to the model picker, automatic failover, and the agent runtime.`
          : `${choice.label} stays out of model selection and automatic failover until a successful retest.`}
      </p>
    </>
  );
}

export default function ProvidersTab({ setProfile }: { setProfile: (p: Partial<AppSlice['profile']>) => void }) {
  const autoProvider = useStore((s) => s.autoProvider);
  const setAutoProvider = useStore((s) => s.setAutoProvider);
  const addNotification = useStore((s) => s.addNotification);

  const [rows, setRows] = useState<ProviderInfo[]>([]);
  const [loading, setLoading] = useState(true);
  const [selected, setSelected] = useState('openai');
  const [testing, setTesting] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  const refresh = useCallback(async (force = false) => {
    setLoading(true);
    try {
      if (force) invalidateCache('providers');
      const list = await cached('providers', CACHE_TTL, () => providerList());
      setRows(list);
    } catch (cause) {
      setRows([]);
      addNotification(`Could not load providers — ${errText(cause)}`, 'error');
    } finally {
      setLoading(false);
    }
  }, [addNotification]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const rowFor = useCallback(
    (provider: string) => rows.find((row) => row.provider === provider),
    [rows],
  );

  const extras = useMemo(
    () => rows.filter((row) => !FEATURED.some((choice) => choice.id === row.provider)),
    [rows],
  );

  const active = useMemo(() => rows.filter((row) => row.has_key), [rows]);
  const usable = useMemo(() => rows.filter(isProviderUsable), [rows]);
  const attention = useMemo(
    () => rows.filter((row) => row.has_key && !isProviderUsable(row)),
    [rows],
  );

  const visibleFeatured = useMemo(
    () =>
      FEATURED.filter((choice) =>
        matchesQuery(query, choice.label, choice.id, rowFor(choice.id)?.name),
      ),
    [query, rowFor],
  );
  const visibleExtras = useMemo(
    () => extras.filter((row) => matchesQuery(query, row.name, row.provider)),
    [extras, query],
  );
  const noMatches = visibleFeatured.length === 0 && visibleExtras.length === 0;

  const selectedRow = rowFor(selected);
  const selectedStatus = describeProviderStatus(selected, selectedRow);
  const selectedIsCustom = selected === 'custom';
  const selectedChoice = choiceFor(selected, selectedRow);

  const selectProvider = (provider: string) => {
    setSelected(provider);
    setActionError(null);
  };

  const handleTest = async (provider: string) => {
    if (testing) return;
    setTesting(provider);
    setActionError(null);
    try {
      const result = await providerTest(provider);
      invalidateProviderModelCatalog(provider);
      await refresh(true);
      // Availability-bearing failures have their own typed status line below;
      // only show the extra error for a test that did not classify itself.
      if (!result.ok && result.error && !result.availability) {
        setActionError(friendlyProviderError(result.error));
      }
    } catch (cause) {
      setActionError(friendlyProviderError(cause instanceof Error ? cause.message : String(cause)));
    } finally {
      setTesting(null);
    }
  };

  const handleDisconnect = async (provider: string) => {
    try {
      if (AUTH_DRIVER_PROVIDERS.has(provider)) {
        await providerAuthLogout(provider);
      } else {
        await providerClear(provider);
      }
      invalidateProviderModelCatalog(provider);
      if (!FEATURED.some((choice) => choice.id === provider)) {
        setSelected('openai');
      }
      await refresh(true);
    } catch (cause) {
      addNotification(`Could not disconnect ${provider} — ${errText(cause)}`, 'error');
    }
  };

  const handleConnected = (provider: string) => {
    setSelected(provider);
    invalidateProviderModelCatalog(provider);
    void refresh(true);
    void providerGet(provider).then((connection) => {
      if (connection?.has_key) {
        setProfile({ aiEditApiProvider: provider, aiModel: connection.model || undefined });
      }
    }).catch(() => {});
  };

  const renderSelectorItem = (provider: string, label: string, row?: ProviderInfo) => {
    const status = describeProviderStatus(provider, row);
    return (
      <button
        key={provider}
        type="button"
        className="haru-provider-item"
        aria-current={selected === provider ? 'true' : undefined}
        aria-label={`${label} — ${status.label}`}
        title={status.label}
        onClick={() => selectProvider(provider)}
      >
        <ProviderMark provider={provider} size={16} muted={selected !== provider} />
        <span className="haru-provider-item-copy">
          <span className="haru-provider-item-name">{label}</span>
          <span className="haru-provider-item-status" data-tone={status.tone}>
            <StatusDot status={status} />
            {selectorStatus(status)}
          </span>
        </span>
      </button>
    );
  };

  const selectedIntro = selectedRow?.has_key ? selectedStatus.detail : selectedChoice.description;

  return (
    <div className="haru-providers-page">
      <div className="haru-providers-toolbar">
        <label className="haru-providers-search">
          <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.7} color="var(--text-faint)" />
          <input
            type="search"
            aria-label="Search providers"
            placeholder="Search providers"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            spellCheck={false}
          />
        </label>
        <div className="haru-providers-toolbar-actions">
          <span className="haru-providers-summary" aria-live="polite">
            {loading
              ? 'Reading providers…'
              : `${usable.length} ready${attention.length > 0 ? ` · ${attention.length} need attention` : ''}`}
          </span>
          <button
            type="button"
            className="haru-provider-refresh"
            disabled={loading}
            onClick={() => void refresh(true)}
          >
            <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.5} color="currentColor" />
            Refresh
          </button>
        </div>
      </div>

      <div className="haru-providers-shell">
        <aside className="haru-providers-list" aria-label="Provider selector">
          <nav aria-label="Providers">
            {visibleFeatured.map((choice) =>
              renderSelectorItem(choice.id, rowFor(choice.id)?.name ?? choice.label, rowFor(choice.id)),
            )}
          </nav>

          {visibleExtras.length > 0 && (
            <>
              <div className="haru-providers-group-label">Saved connections</div>
              <nav aria-label="Saved provider connections">
                {visibleExtras.map((row) =>
                  renderSelectorItem(row.provider, row.name ?? row.provider, row),
                )}
              </nav>
            </>
          )}

          {noMatches && (
            <p className="haru-providers-empty">
              No providers match “{query.trim()}”.
            </p>
          )}

          {active.length > 1 && (
            <div className="haru-providers-failover">
              <div>
                <span>Automatic failover</span>
                <small>{usable.length} usable</small>
              </div>
              <button
                type="button"
                aria-label="Toggle automatic failover"
                aria-pressed={autoProvider}
                className="haru-providers-switch"
                data-on={autoProvider || undefined}
                onClick={() => setAutoProvider(!autoProvider)}
              >
                <span />
              </button>
            </div>
          )}
        </aside>

        <section className="haru-provider-detail" aria-live="polite">
          <div className="haru-provider-detail-head">
            <div className="haru-provider-mark">
              <ProviderMark provider={selected} size={26} />
            </div>
            <div className="haru-provider-detail-title">
              <div className="haru-provider-title-row">
                <h2>{selectedChoice.label}</h2>
                <span className="haru-provider-status-badge" data-tone={selectedStatus.tone}>
                  {selectedStatus.label}
                </span>
              </div>
              <p>{selectedIntro}</p>
            </div>
          </div>

          {selectedRow?.has_key ? (
            <>
              <ConnectedProviderDetail
                provider={selected}
                row={selectedRow}
                status={selectedStatus}
                testing={testing === selected}
                onTest={() => void handleTest(selected)}
                onDisconnect={() => void handleDisconnect(selected)}
              />
              {actionError && <div className="haru-provider-error" role="alert">{actionError}</div>}
            </>
          ) : selectedIsCustom ? (
            <AnyApiForm
              onConnected={(provider, model) => {
                handleConnected(provider);
                setProfile({ aiEditApiProvider: provider, aiModel: model || undefined });
              }}
            />
          ) : (
            <>
              <ProviderAccountCard
                provider={selected}
                label={selectedChoice.label}
                accentHex="var(--text-main)"
                quiet
                showHeading={false}
                showMethodDescription={!FEATURED.some((choice) => choice.id === selected)}
                onConnected={() => handleConnected(selected)}
              />
              {actionError && <div className="haru-provider-error" role="alert">{actionError}</div>}
            </>
          )}

          <div className="haru-provider-detail-foot">
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={11} strokeWidth={1.8} color="var(--text-faint)" />
            Keys are encrypted by the backend and never returned to this window.
          </div>
        </section>
      </div>
    </div>
  );
}
