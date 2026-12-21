import { useCallback, useEffect, useId, useMemo, useState, type CSSProperties, type ReactNode } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  CheckCircleIcon,
  PencilSimpleIcon,
  PlugsConnectedIcon,
  PlusIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { Modal } from '../../ui/Modal';
import { Input } from '../../ui/Input';
import { Button } from '../../ui/button';
import { StateBlock } from '../../../packages/ui/patterns/StateBlock';
import { F, Section, chipStyle, errorText } from '../../../packages/settings/shared';
import {
  connectorAuditList,
  connectorCreate,
  connectorDelete,
  connectorKinds,
  connectorList,
  connectorTest,
  connectorUpdate,
  type ConnectorCallLog,
  type ConnectorKindInfo,
  type ConnectorSummary,
  type ConnectorUpdatePatch,
} from '../../../lib/api/connectors';

interface TestState {
  pending: boolean;
  ok?: boolean;
  text: string;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  return null;
}

function configOf(connector: ConnectorSummary): Record<string, unknown> {
  const raw = connector.config_json ?? connector.config;
  if (typeof raw === 'string') {
    try {
      return asRecord(JSON.parse(raw)) ?? {};
    } catch {
      return {};
    }
  }
  return asRecord(raw) ?? {};
}

function secretCount(connector: ConnectorSummary): number {
  if (Array.isArray(connector.configured_secrets)) return connector.configured_secrets.length;
  const legacy = connector.has_secret;
  if (typeof legacy === 'boolean') return legacy ? 1 : 0;
  if (legacy && typeof legacy === 'object') {
    return Object.values(legacy).filter(Boolean).length;
  }
  return 0;
}

function logOk(log: ConnectorCallLog): boolean {
  if (typeof log.ok === 'boolean') return log.ok;
  if (typeof log.success === 'boolean') return log.success;
  if (typeof log.status === 'number') return log.status >= 200 && log.status < 300;
  return !log.error;
}

function logAction(log: ConnectorCallLog): string {
  return typeof log.action === 'string' && log.action ? log.action : 'call';
}

function logTime(log: ConnectorCallLog): string {
  const ms =
    typeof log.created_at_ms === 'number'
      ? log.created_at_ms
      : typeof log.at_ms === 'number'
        ? log.at_ms
        : undefined;
  if (!ms) return '';
  const date = new Date(ms);
  return Number.isNaN(date.getTime()) ? '' : date.toLocaleTimeString();
}

function logDetail(log: ConnectorCallLog): string {
  if (typeof log.error === 'string' && log.error) return log.error;
  if (typeof log.detail === 'string' && log.detail) return log.detail;
  if (typeof log.result_preview === 'string' && log.result_preview) return log.result_preview;
  if (typeof log.status === 'number') return `status ${log.status}`;
  if (typeof log.status === 'string' && log.status && log.status !== 'ok') return log.status;
  return '';
}

const selectStyle: CSSProperties = {
  width: '100%',
  minHeight: 32,
  padding: '7px 10px',
  background: 'var(--bg-base)',
  border: '1px solid var(--border)',
  borderRadius: 'var(--radius-input)',
  color: 'var(--text-main)',
  fontFamily: F.sans,
  fontSize: 'var(--font-sm)',
};

const fieldLabelStyle: CSSProperties = {
  display: 'block',
  marginBottom: 4,
  fontFamily: F.sans,
  fontSize: 'var(--font-3xs)',
  fontWeight: 500,
  letterSpacing: '0.05em',
  textTransform: 'uppercase',
  color: 'var(--text-muted)',
};

function Banner({ tone, children }: { tone: 'error' | 'form'; children: ReactNode }) {
  return (
    <div
      role="alert"
      style={{
        padding: tone === 'error' ? '10px 14px' : '8px 12px',
        borderRadius: 6,
        fontFamily: F.sans,
        fontSize: 'var(--font-xs)',
        background: 'color-mix(in srgb, var(--error) 8%, transparent)',
        border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
        color: 'var(--error)',
      }}
    >
      {children}
    </div>
  );
}

export default function ConnectorsTab() {
  const [kinds, setKinds] = useState<ConnectorKindInfo[]>([]);
  const [connectors, setConnectors] = useState<ConnectorSummary[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [dialogOpen, setDialogOpen] = useState(false);
  const [editing, setEditing] = useState<ConnectorSummary | null>(null);
  const [kindId, setKindId] = useState('');
  const [name, setName] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [botIds, setBotIds] = useState('');
  const [configValues, setConfigValues] = useState<Record<string, string>>({});
  const [secretValues, setSecretValues] = useState<Record<string, string>>({});
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const [busyId, setBusyId] = useState<string | null>(null);
  const [testState, setTestState] = useState<Record<string, TestState>>({});

  const [auditFor, setAuditFor] = useState<string | null>(null);
  const [auditLogs, setAuditLogs] = useState<Record<string, ConnectorCallLog[]>>({});
  const [auditLoading, setAuditLoading] = useState<string | null>(null);
  const [auditErrors, setAuditErrors] = useState<Record<string, string | null>>({});

  const kindSelectId = useId();

  const refreshConnectors = useCallback(async () => {
    try {
      setConnectors(await connectorList());
    } catch (cause) {
      setError(errorText(cause, 'Could not load connectors.'));
    }
  }, []);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    const [kindResult, listResult] = await Promise.allSettled([
      connectorKinds(),
      connectorList(),
    ]);
    if (kindResult.status === 'fulfilled') {
      setKinds(kindResult.value);
    } else {
      setKinds([]);
      setError(errorText(kindResult.reason, 'Could not load connector types.'));
    }
    if (listResult.status === 'fulfilled') {
      setConnectors(listResult.value);
    } else {
      setConnectors([]);
      setError(errorText(listResult.reason, 'Could not load connectors.'));
    }
    setLoading(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const selectedKind = useMemo(
    () => kinds.find((kind) => kind.id === kindId),
    [kinds, kindId],
  );

  const openAdd = () => {
    setEditing(null);
    setKindId(kinds[0]?.id ?? '');
    setName('');
    setEnabled(true);
    setBotIds('');
    setConfigValues({});
    setSecretValues({});
    setFormError(null);
    setDialogOpen(true);
  };

  const openEdit = (connector: ConnectorSummary) => {
    const kind = kinds.find((candidate) => candidate.id === connector.kind);
    const config = configOf(connector);
    const nextConfig: Record<string, string> = {};
    const nextSecrets: Record<string, string> = {};
    for (const field of kind?.config_fields ?? []) {
      if (field.secret) {
        // Secrets are never prefilled; a blank value keeps the stored secret.
        nextSecrets[field.key] = '';
      } else {
        const value = config[field.key];
        nextConfig[field.key] =
          value == null ? '' : typeof value === 'string' ? value : String(value);
      }
    }
    setEditing(connector);
    setKindId(connector.kind);
    setName(connector.name);
    setEnabled(connector.enabled !== false);
    setBotIds((connector.bot_ids ?? []).join(', '));
    setConfigValues(nextConfig);
    setSecretValues(nextSecrets);
    setFormError(null);
    setDialogOpen(true);
  };

  const closeDialog = useCallback(() => {
    if (saving) return;
    setDialogOpen(false);
  }, [saving]);

  const handleKindChange = (nextKindId: string) => {
    setKindId(nextKindId);
    setConfigValues({});
    setSecretValues({});
    setFormError(null);
  };

  const handleSave = async () => {
    if (!kindId) {
      setFormError('Choose a connector kind.');
      return;
    }
    const trimmedName = name.trim();
    if (!trimmedName) {
      setFormError('Enter a connector name.');
      return;
    }

    const fields = selectedKind?.config_fields ?? [];
    const config: Record<string, unknown> = {};
    const secrets: Record<string, string> = {};
    for (const field of fields) {
      if (field.secret) {
        const value = (secretValues[field.key] ?? '').trim();
        if (value) {
          secrets[field.key] = value;
        } else if (!editing && field.required) {
          setFormError(`${field.label || field.key} is required.`);
          return;
        }
      } else {
        const value = (configValues[field.key] ?? '').trim();
        if (value) {
          config[field.key] = value;
        } else if (field.required) {
          setFormError(`${field.label || field.key} is required.`);
          return;
        }
      }
    }

    const allowedCrew = botIds
      .split(/[\s,]+/)
      .map((entry) => entry.trim())
      .filter(Boolean);

    setSaving(true);
    setFormError(null);
    try {
      if (editing) {
        const patch: ConnectorUpdatePatch = {
          name: trimmedName,
          config,
          enabled,
          bot_ids: allowedCrew,
        };
        if (Object.keys(secrets).length > 0) patch.secrets = secrets;
        await connectorUpdate(editing.id, patch);
      } else {
        await connectorCreate({
          kind: kindId,
          name: trimmedName,
          config,
          secrets,
          enabled,
          bot_ids: allowedCrew,
        });
      }
      setDialogOpen(false);
      setEditing(null);
      await refreshConnectors();
    } catch (cause) {
      setFormError(errorText(cause, 'Could not save the connector.'));
    } finally {
      setSaving(false);
    }
  };

  const handleToggle = async (connector: ConnectorSummary) => {
    setBusyId(connector.id);
    setError(null);
    try {
      const updated = await connectorUpdate(connector.id, { enabled: !connector.enabled });
      setConnectors((current) =>
        current.map((item) =>
          item.id === connector.id
            ? { ...item, ...updated, enabled: updated.enabled }
            : item,
        ),
      );
    } catch (cause) {
      setError(errorText(cause, 'Could not update the connector.'));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (connector: ConnectorSummary) => {
    setBusyId(connector.id);
    setError(null);
    try {
      await connectorDelete(connector.id);
      setConnectors((current) => current.filter((item) => item.id !== connector.id));
      if (auditFor === connector.id) setAuditFor(null);
      await refreshConnectors();
    } catch (cause) {
      setError(errorText(cause, 'Could not delete the connector.'));
    } finally {
      setBusyId(null);
    }
  };

  const handleTest = async (connector: ConnectorSummary) => {
    setTestState((current) => ({
      ...current,
      [connector.id]: { pending: true, text: 'Testing connection…' },
    }));
    try {
      const result = await connectorTest(connector.id);
      const text =
        result.message?.trim() ||
        (result.ok ? 'Connection succeeded.' : 'Connection failed.');
      const withLatency =
        typeof result.latency_ms === 'number' ? `${text} · ${result.latency_ms} ms` : text;
      setTestState((current) => ({
        ...current,
        [connector.id]: { pending: false, ok: result.ok, text: withLatency },
      }));
    } catch (cause) {
      setTestState((current) => ({
        ...current,
        [connector.id]: {
          pending: false,
          ok: false,
          text: errorText(cause, 'Connection test failed.'),
        },
      }));
    }
  };

  const toggleAudit = async (connector: ConnectorSummary) => {
    if (auditFor === connector.id) {
      setAuditFor(null);
      return;
    }
    setAuditFor(connector.id);
    setAuditLoading(connector.id);
    setAuditErrors((current) => ({ ...current, [connector.id]: null }));
    try {
      const logs = await connectorAuditList(connector.id, 20);
      setAuditLogs((current) => ({ ...current, [connector.id]: logs }));
    } catch (cause) {
      setAuditLogs((current) => ({ ...current, [connector.id]: [] }));
      setAuditErrors((current) => ({
        ...current,
        [connector.id]: errorText(cause, 'Could not load the audit log.'),
      }));
    } finally {
      setAuditLoading(null);
    }
  };

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 32,
        color: 'var(--text-main)',
        fontFamily: F.sans,
      }}
    >
      <Section
        title="Connectors"
        action={
          <Button variant="outline" size="sm" type="button" onClick={openAdd}>
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.5} color="currentColor" />
            Add connector
          </Button>
        }
      >
        <p
          style={{
            margin: '0 0 14px',
            maxWidth: 640,
            fontFamily: F.sans,
            fontSize: 'var(--font-xs)',
            lineHeight: 1.55,
            color: 'var(--text-dim)',
          }}
        >
          Connect Aleph to external services such as GitHub, Linear, Notion, Slack,
          email, SMS and webhooks. Connector definitions live in the Rust connector
          service; secret values are stored encrypted and are never shown again after saving.
        </p>

        {error && (
          <div style={{ marginBottom: 10 }}>
            <Banner tone="error">{error}</Banner>
          </div>
        )}

        {loading && (
          <StateBlock
            icon={<PhosphorIcon icon={PlugsConnectedIcon} size={20} strokeWidth={1.5} color="currentColor" />}
            sentence="Loading connectors"
            busy
          />
        )}

        {!loading && connectors.length === 0 && (
          <div
            style={{
              borderRadius: 10,
              background: 'var(--bg-base)',
              boxShadow: 'var(--dock-ring)',
            }}
          >
            <StateBlock
              icon={<PhosphorIcon icon={PlugsConnectedIcon} size={20} strokeWidth={1.5} color="currentColor" />}
              sentence="No connectors yet"
              hint="Add a connector to let agents and crew bots call external services."
              action={
                <Button variant="outline" size="sm" type="button" onClick={openAdd}>
                  <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.5} color="currentColor" />
                  Add connector
                </Button>
              }
            />
          </div>
        )}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {connectors.map((connector) => {
            const kindInfo = kinds.find((kind) => kind.id === connector.kind);
            const kindLabel = kindInfo?.name || connector.kind;
            const secrets = secretCount(connector);
            const test = testState[connector.id];
            const busy = busyId === connector.id;
            const auditOpen = auditFor === connector.id;
            const logs = auditLogs[connector.id] ?? [];
            return (
              <div
                key={connector.id}
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 8,
                  padding: '12px 14px',
                  borderRadius: 10,
                  background: 'var(--bg-base)',
                  boxShadow: 'var(--dock-ring)',
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 10 }}>
                  <span
                    aria-hidden
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: 'var(--radius-circle)',
                      flexShrink: 0,
                      background: connector.enabled ? 'var(--success)' : 'var(--text-faint)',
                    }}
                  />
                  <div style={{ flex: 1, minWidth: 160 }}>
                    <div style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 8 }}>
                      <span
                        style={{
                          fontFamily: F.sans,
                          fontSize: 'var(--font-sm)',
                          fontWeight: 500,
                          color: 'var(--text-main)',
                        }}
                      >
                        {connector.name}
                      </span>
                      <span style={chipStyle('var(--bg-active)', 'var(--text-muted)')}>
                        {kindLabel}
                      </span>
                      <span
                        style={
                          connector.enabled
                            ? chipStyle(
                                'color-mix(in srgb, var(--success) 14%, transparent)',
                                'var(--success)',
                              )
                            : chipStyle('var(--bg-active)', 'var(--text-dim)')
                        }
                      >
                        {connector.enabled ? 'Enabled' : 'Disabled'}
                      </span>
                    </div>
                    <div
                      style={{
                        marginTop: 2,
                        fontFamily: F.sans,
                        fontSize: 'var(--font-xs)',
                        color: 'var(--text-muted)',
                      }}
                    >
                      {`${secrets} secret${secrets === 1 ? '' : 's'} configured${
                        connector.bot_ids.length > 0
                          ? ` · allowed crew: ${connector.bot_ids.join(', ')}`
                          : ''
                      }`}
                    </div>
                  </div>

                  <div style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 4 }}>
                    <Button
                      variant="ghost"
                      size="sm"
                      type="button"
                      aria-label={`Test ${connector.name}`}
                      disabled={test?.pending || busy}
                      onClick={() => void handleTest(connector)}
                    >
                      {test?.pending ? 'Testing…' : 'Test'}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      type="button"
                      aria-label={`Edit ${connector.name}`}
                      disabled={busy}
                      onClick={() => openEdit(connector)}
                    >
                      <PhosphorIcon icon={PencilSimpleIcon} size={12} strokeWidth={1.5} color="currentColor" />
                      Edit
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      type="button"
                      aria-label={`${connector.enabled ? 'Disable' : 'Enable'} ${connector.name}`}
                      disabled={busy}
                      onClick={() => void handleToggle(connector)}
                    >
                      {connector.enabled ? 'Disable' : 'Enable'}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      type="button"
                      aria-label={`Audit log for ${connector.name}`}
                      aria-pressed={auditOpen}
                      disabled={auditLoading === connector.id}
                      onClick={() => void toggleAudit(connector)}
                    >
                      {auditOpen ? 'Hide audit' : 'Audit'}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      type="button"
                      aria-label={`Delete ${connector.name}`}
                      disabled={busy}
                      style={{ color: 'var(--error)' }}
                      onClick={() => void handleDelete(connector)}
                    >
                      <PhosphorIcon icon={TrashIcon} size={12} strokeWidth={1.5} color="currentColor" />
                      Delete
                    </Button>
                  </div>
                </div>

                {test && (
                  <div
                    role="status"
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      gap: 6,
                      fontFamily: F.sans,
                      fontSize: 'var(--font-xs)',
                      color:
                        test.pending || test.ok === undefined
                          ? 'var(--text-muted)'
                          : test.ok
                            ? 'var(--success)'
                            : 'var(--error)',
                    }}
                  >
                    {!test.pending && test.ok !== undefined && (
                      <PhosphorIcon
                        icon={test.ok ? CheckCircleIcon : WarningCircleIcon}
                        size={13}
                        strokeWidth={1.5}
                        color="currentColor"
                      />
                    )}
                    <span>{test.text}</span>
                  </div>
                )}

                {auditOpen && (
                  <div
                    style={{
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 6,
                      paddingTop: 8,
                      borderTop: '1px solid var(--border-subtle)',
                    }}
                  >
                    <div
                      style={{
                        fontFamily: F.mono,
                        fontSize: 'var(--font-3xs)',
                        letterSpacing: '0.1em',
                        textTransform: 'uppercase',
                        color: 'var(--text-dim)',
                      }}
                    >
                      Recent calls
                    </div>
                    {auditLoading === connector.id && (
                      <div role="status" style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)' }}>
                        Loading audit log…
                      </div>
                    )}
                    {auditLoading !== connector.id && auditErrors[connector.id] && (
                      <div role="alert" style={{ fontSize: 'var(--font-xs)', color: 'var(--error)' }}>
                        {auditErrors[connector.id]}
                      </div>
                    )}
                    {auditLoading !== connector.id &&
                      !auditErrors[connector.id] &&
                      logs.length === 0 && (
                        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)' }}>
                          No calls recorded yet.
                        </div>
                      )}
                    {auditLoading !== connector.id && logs.length > 0 && (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                        {logs.map((log, index) => {
                          const ok = logOk(log);
                          const detail = logDetail(log);
                          const time = logTime(log);
                          return (
                            <div
                              key={typeof log.id === 'string' ? log.id : `${index}-${logAction(log)}`}
                              style={{
                                display: 'flex',
                                alignItems: 'baseline',
                                flexWrap: 'wrap',
                                gap: 8,
                                fontFamily: F.mono,
                                fontSize: 'var(--font-2xs)',
                                color: 'var(--text-muted)',
                              }}
                            >
                              <span style={{ color: ok ? 'var(--success)' : 'var(--error)' }}>
                                {ok ? 'ok' : 'failed'}
                              </span>
                              <span style={{ color: 'var(--text-main)' }}>{logAction(log)}</span>
                              {detail && (
                                <span
                                  style={{
                                    flex: 1,
                                    minWidth: 0,
                                    overflow: 'hidden',
                                    textOverflow: 'ellipsis',
                                    whiteSpace: 'nowrap',
                                  }}
                                >
                                  {detail}
                                </span>
                              )}
                              {time && <span style={{ color: 'var(--text-dim)' }}>{time}</span>}
                            </div>
                          );
                        })}
                      </div>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>

        {!loading && connectors.length > 0 && (
          <div style={{ marginTop: 10, display: 'flex', justifyContent: 'flex-end' }}>
            <Button variant="ghost" size="sm" type="button" onClick={() => void refreshConnectors()}>
              <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.5} color="currentColor" />
              Refresh
            </Button>
          </div>
        )}
      </Section>

      <Modal
        open={dialogOpen}
        onClose={closeDialog}
        title={editing ? 'Edit connector' : 'Add connector'}
        ariaLabel={editing ? 'Edit connector' : 'Add connector'}
        size="md"
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void handleSave();
          }}
          style={{ display: 'flex', flexDirection: 'column', gap: 14 }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <label htmlFor={kindSelectId} style={fieldLabelStyle}>
              Connector kind
            </label>
            <select
              id={kindSelectId}
              value={kindId}
              disabled={Boolean(editing) || kinds.length === 0}
              onChange={(event) => handleKindChange(event.target.value)}
              style={selectStyle}
            >
              {kinds.length === 0 && <option value="">No connector kinds available</option>}
              {kinds.map((kind) => (
                <option key={kind.id} value={kind.id}>
                  {kind.name || kind.id}
                </option>
              ))}
            </select>
            {selectedKind?.description && (
              <span
                style={{
                  fontFamily: F.sans,
                  fontSize: 'var(--font-2xs)',
                  color: 'var(--text-dim)',
                  lineHeight: 1.45,
                }}
              >
                {selectedKind.description}
              </span>
            )}
          </div>

          <Input
            label="Name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="e.g. GitHub work"
            autoComplete="off"
          />

          {(selectedKind?.config_fields ?? []).map((field) => {
            const isSecret = Boolean(field.secret);
            const value = isSecret
              ? secretValues[field.key] ?? ''
              : configValues[field.key] ?? '';
            const placeholder = isSecret
              ? editing
                ? 'Leave blank to keep the saved value'
                : field.placeholder ?? ''
              : field.placeholder ?? '';
            return (
              <Input
                key={field.key}
                label={field.label || field.key}
                type={isSecret ? 'password' : 'text'}
                value={value}
                onChange={(event) => {
                  const next = event.target.value;
                  if (isSecret) {
                    setSecretValues((current) => ({ ...current, [field.key]: next }));
                  } else {
                    setConfigValues((current) => ({ ...current, [field.key]: next }));
                  }
                }}
                placeholder={placeholder}
                required={!editing && Boolean(field.required)}
                autoComplete={isSecret ? 'new-password' : 'off'}
              />
            );
          })}

          <label
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              fontFamily: F.sans,
              fontSize: 'var(--font-xs)',
              color: 'var(--text-main)',
            }}
          >
            <input
              type="checkbox"
              checked={enabled}
              onChange={(event) => setEnabled(event.target.checked)}
            />
            Enabled
          </label>

          <Input
            label="Allowed crew IDs (optional)"
            value={botIds}
            onChange={(event) => setBotIds(event.target.value)}
            placeholder="bot-a, bot-b"
            autoComplete="off"
          />

          {formError && <Banner tone="form">{formError}</Banner>}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 4 }}>
            <Button variant="ghost" type="button" onClick={closeDialog} disabled={saving}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving}>
              {saving ? 'Saving…' : 'Save connector'}
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
}
