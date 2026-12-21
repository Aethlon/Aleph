import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  PackageIcon as Package01Icon,
  TrashIcon as Delete02Icon,
  WarningCircleIcon as Alert02Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  WarningCircleIcon as AlertCircleIcon,
  DatabaseIcon as Database02Icon,
  CubeIcon as ContainerIcon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
} from '@phosphor-icons/react';
import { Section, F, Switch, GhostButton, chipStyle } from '../../../packages/settings/shared';
import { Loader } from '../../../packages/motion/primitives/Loader';
import { useStore } from '../../../store';
import { useBuiltinTool, type BuiltinToolId } from '../../../lib/builtinTools';
import {
  listExtensions,
  setExtensionEnabled,
  uninstallExtension,
  extensionErrorText,
  type ExtensionListing,
  type ExtensionRecord,
} from '../../../lib/extensions/api';

/* A built-in surface is not an installed extension: it ships with Haru. It is
   listed here because this is where a user manages what appears in the
   workbench, and it can be disabled without uninstalling anything. */
function BuiltinToolRow({
  id,
  name,
  description,
  icon,
}: {
  id: BuiltinToolId;
  name: string;
  description: string;
  icon: typeof Database02Icon;
}) {
  const [enabled, setEnabled] = useBuiltinTool(id);

  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 12,
        padding: '12px 14px',
        borderRadius: 10,
        background: 'var(--bg-base)',
        boxShadow: 'var(--dock-ring)',
        opacity: enabled ? 1 : 0.72,
      }}
    >
      <div
        style={{
          width: 32, height: 32, borderRadius: 'var(--radius-input)', flexShrink: 0,
          background: 'var(--bg-card)', border: '1px solid var(--border)',
          display: 'flex', alignItems: 'center', justifyContent: 'center',
          color: enabled ? 'var(--accent)' : 'var(--text-muted)',
        }}
      >
        <PhosphorIcon icon={icon} size={15} strokeWidth={1.5} color="currentColor" />
      </div>

      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>
            {name}
          </span>
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)' }}>
            BUILT-IN
          </span>
        </div>
        <div style={{ marginTop: 3, fontSize: 'var(--font-xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
          {description}
        </div>
      </div>

      {enabled && (
        <GhostButton
          onClick={() => {
            window.dispatchEvent(new CustomEvent('haru:open-tool-view', { detail: { id } }));
          }}
        >
          <PhosphorIcon icon={ArrowUpRight01Icon} size={12} strokeWidth={1.5} color="currentColor" />
          Open
        </GhostButton>
      )}
      <Switch on={enabled} onToggle={() => setEnabled(!enabled)} label={`${name} enabled`} />
    </div>
  );
}

/* Extensions tab: every installed folder gets a row, valid or not. A broken
   extension is shown with the backend's own message rather than dropped,
   because "3 installed, 1 broken" is the only answer that lets someone fix it. */

/** The empty state, worded as an instruction: this is a drop-in folder. */
function EmptyState({ root }: { root: string }) {
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <div style={{ fontSize: 'var(--font-sm)', fontFamily: F.sans, color: 'var(--text-muted)' }}>
        No extensions installed.
      </div>
      <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-dim)', lineHeight: 1.6 }}>
        An extension is a folder containing an <code style={{ fontFamily: F.mono }}>extension.json</code> manifest.
        Drop one in <code style={{ fontFamily: F.mono }}>{root}</code> and it appears here — no install step,
        no marketplace, and no code executed.
      </div>
    </div>
  );
}

function ExtensionRow({
  record,
  busy,
  onToggle,
  onUninstall,
}: {
  record: ExtensionRecord;
  busy: boolean;
  onToggle: (record: ExtensionRecord, enabled: boolean) => void;
  onUninstall: (record: ExtensionRecord) => void;
}) {
  const manifest = record.manifest;
  // A broken extension still has a folder name, and that is the only handle the
  // commands accept — so the row is keyed by it too, and it is what is shown.
  const publisher = manifest?.publisher ?? manifest?.id.split('.')[0] ?? null;

  return (
    <div
      data-testid="extension-row"
      data-folder={record.folder}
      data-valid={record.valid}
      data-enabled={record.enabled}
      style={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: 12,
        padding: '12px 14px',
        borderRadius: 10,
        background: 'var(--bg-base)',
        boxShadow: 'var(--dock-ring)',
        opacity: record.valid && !record.enabled ? 0.7 : 1,
      }}
    >
      <div
        style={{
          width: 32, height: 32, borderRadius: 'var(--radius-input)', flexShrink: 0,
          background: 'var(--bg-card)', border: '1px solid var(--border)',
          display: 'flex', alignItems: 'center', justifyContent: 'center',
          color: record.valid ? 'var(--accent)' : 'var(--error)',
        }}
      >
        <PhosphorIcon icon={Package01Icon} size={15} strokeWidth={1.5} color="currentColor" />
      </div>

      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, fontFamily: F.sans, color: 'var(--text-main)' }}>
            {manifest?.name ?? record.folder}
          </span>
          {manifest && (
            <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)' }}>
              v{manifest.version}
            </span>
          )}
          {record.valid ? (
            record.enabled ? (
              <span style={chipStyle('color-mix(in srgb, var(--success) 14%, transparent)', 'var(--success)')}>
                ENABLED
              </span>
            ) : (
              <span style={chipStyle('var(--bg-active)', 'var(--text-muted)')}>DISABLED</span>
            )
          ) : (
            <span style={chipStyle('color-mix(in srgb, var(--error) 14%, transparent)', 'var(--error)')}>
              BROKEN
            </span>
          )}
        </div>

        <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)', marginTop: 2 }}>
          {manifest?.description ?? (
            <span style={{ color: 'var(--text-dim)' }}>No description</span>
          )}
        </div>

        <div
          style={{
            display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', marginTop: 6,
            fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)',
          }}
        >
          <span title="Publisher">{publisher ? `by ${publisher}` : 'publisher unknown'}</span>
          {manifest && <span>·</span>}
          {manifest && <span title="Folder under the extensions directory">{record.folder}</span>}
          {manifest && <span>·</span>}
          {manifest && (
            <span title="Manifest identifier, used for enable/disable">{manifest.id}</span>
          )}
        </div>

        {manifest && manifest.capabilities.length > 0 && (
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', marginTop: 6 }}>
            {manifest.capabilities.map((capability) => (
              <span
                key={capability}
                data-testid="extension-capability"
                style={chipStyle('var(--bg-active)', 'var(--text-muted)')}
              >
                {capability}
              </span>
            ))}
          </div>
        )}

        {!record.valid && record.error && (
          <div
            data-testid="extension-error"
            style={{
              marginTop: 6,
              fontSize: 'var(--font-2xs)',
              fontFamily: F.mono,
              color: 'var(--error)',
              lineHeight: 1.5,
              whiteSpace: 'pre-wrap',
              wordBreak: 'break-word',
            }}
          >
            {/* Verbatim from the backend. It names the offending value and, for
                an unknown capability, every value that would have worked. */}
            {record.error}
          </div>
        )}
      </div>

      <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexShrink: 0, paddingTop: 2 }}>
        {record.valid ? (
          <Switch
            on={record.enabled}
            label={`${record.enabled ? 'Disable' : 'Enable'} ${manifest?.name ?? record.folder}`}
            onToggle={() => onToggle(record, !record.enabled)}
          />
        ) : (
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
            <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.5} color="currentColor" />
            not loaded
          </span>
        )}
        <GhostButton
          onClick={() => onUninstall(record)}
          disabled={busy}
          tone="danger"
          title={`Delete the ${record.folder} folder`}
        >
          Uninstall
        </GhostButton>
      </div>
    </div>
  );
}

export default function ExtensionsTab() {
  const addNotification = useStore((s) => s.addNotification);
  const [listing, setListing] = useState<ExtensionListing | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** The folder currently being written to, so one row can show progress. */
  const [busyFolder, setBusyFolder] = useState<string | null>(null);
  /** Folder awaiting confirmation of its uninstall. */
  const [confirming, setConfirming] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setListing(await listExtensions());
    } catch (e: unknown) {
      setError(extensionErrorText(e));
      setListing(null);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleToggle = async (record: ExtensionRecord, enabled: boolean) => {
    setBusyFolder(record.folder);
    try {
      await setExtensionEnabled(record.folder, enabled);
      await load();
    } catch (e: unknown) {
      // The row is left as it was rather than optimistically flipped: an
      // enable that did not persist must not look like it did.
      setError(extensionErrorText(e));
      addNotification(`Could not ${enabled ? 'enable' : 'disable'} the extension — ${extensionErrorText(e)}`, 'error');
    } finally {
      setBusyFolder(null);
    }
  };

  const handleUninstall = async (record: ExtensionRecord) => {
    if (confirming !== record.folder) {
      // Uninstall deletes a folder from disk. Two steps, and the second names
      // what it deletes.
      setConfirming(record.folder);
      return;
    }
    setBusyFolder(record.folder);
    setConfirming(null);
    try {
      await uninstallExtension(record.folder);
      addNotification(`Uninstalled ${record.manifest?.name ?? record.folder}`, 'success');
      await load();
    } catch (e: unknown) {
      setError(extensionErrorText(e));
      addNotification(`Could not uninstall the extension — ${extensionErrorText(e)}`, 'error');
    } finally {
      setBusyFolder(null);
    }
  };

  const extensions = listing?.extensions ?? [];

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 32, color: 'var(--text-main)', fontFamily: F.sans }}>
      <Section title="Built-in tools">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <BuiltinToolRow
            id="database"
            name="Database & SQL"
            description="Browse schemas and tables, inspect columns, and run SQL against SQLite or PostgreSQL."
            icon={Database02Icon}
          />
          <BuiltinToolRow
            id="docker"
            name="Docker"
            description="Inspect containers, logs, stats and images for the open project."
            icon={ContainerIcon}
          />
        </div>
      </Section>

      <Section
        title="Installed Extensions"
        action={<GhostButton onClick={() => void load()} disabled={loading}>{loading ? 'Refreshing…' : 'Refresh'}</GhostButton>}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12, flexWrap: 'wrap' }}>
          <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
            {loading && extensions.length === 0
              ? 'Scanning…'
              : `${listing?.installed ?? 0} installed, ${listing?.broken ?? 0} broken`}
          </span>
          {listing && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: F.mono }}>
              {listing.root}
            </span>
          )}
        </div>

        {/* A state file that could not be parsed is reported rather than
            swallowed: it means every extension is being treated as enabled, and
            the user's disable decisions are not in effect. */}
        {listing?.state_error && (
          <div
            data-testid="extension-state-error"
            style={{
              display: 'flex', alignItems: 'flex-start', gap: 8,
              padding: '10px 12px', borderRadius: 'var(--radius-input)', marginBottom: 10,
              background: 'color-mix(in srgb, var(--error) 8%, transparent)',
              border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
              color: 'var(--error)', fontSize: 'var(--font-2xs)', fontFamily: F.mono, lineHeight: 1.5,
            }}
          >
            <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.5} color="currentColor" />
            <span>{listing.state_error}</span>
          </div>
        )}

        {error && (
          <div
            data-testid="extension-list-error"
            style={{
              padding: '10px 14px', borderRadius: 6, fontSize: 'var(--font-xs)', marginBottom: 10,
              background: 'color-mix(in srgb, var(--error) 8%, transparent)',
              border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)', color: 'var(--error)',
            }}
          >
            {error}
          </div>
        )}

        {listing && extensions.length === 0 && !error && <EmptyState root={listing.root} />}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {extensions.map((record) => (
            <div key={record.folder}>
              <ExtensionRow
                record={record}
                busy={busyFolder === record.folder}
                onToggle={handleToggle}
                onUninstall={handleUninstall}
              />
              {confirming === record.folder && (
                <div
                  data-testid="extension-uninstall-confirm"
                  style={{
                    display: 'flex', alignItems: 'center', gap: 12,
                    marginTop: 6, padding: '10px 14px', borderRadius: 'var(--radius-input)',
                    background: 'color-mix(in srgb, var(--error) 6%, transparent)',
                    border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
                  }}
                >
                  <span style={{ flex: 1, fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-main)' }}>
                    Delete the <code style={{ fontFamily: F.mono }}>{record.folder}</code> folder and everything in
                    it? This cannot be undone.
                  </span>
                  <button
                    onClick={() => handleUninstall(record)}
                    disabled={busyFolder === record.folder}
                    style={{
                      display: 'inline-flex', alignItems: 'center', gap: 6,
                      padding: '5px 12px', borderRadius: 'var(--radius-input)', cursor: busyFolder === record.folder ? 'default' : 'pointer',
                      border: '1px solid color-mix(in srgb, var(--error) 40%, transparent)',
                      background: 'transparent', color: 'var(--error)',
                      fontSize: 'var(--font-3xs)', fontFamily: F.sans, fontWeight: 500,
                      opacity: busyFolder === record.folder ? 0.6 : 1,
                    }}
                  >
                    {busyFolder === record.folder ? <Loader size={3} /> : (
                      <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.5} color="currentColor" />
                    )}
                    Delete
                  </button>
                  <button
                    onClick={() => setConfirming(null)}
                    style={{
                      padding: '5px 12px', borderRadius: 'var(--radius-input)', cursor: 'pointer',
                      border: '1px solid var(--border)', background: 'var(--bg-card)', color: 'var(--text-muted)',
                      fontSize: 'var(--font-3xs)', fontFamily: F.sans, fontWeight: 500,
                    }}
                  >
                    Cancel
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      </Section>

      <Section title="How Extensions Work">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-dim)', lineHeight: 1.6 }}>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            An extension contributes and never executes. There is no script host, so a manifest cannot
            misbehave however it is written.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            Enable/disable is remembered per extension id in <code style={{ fontFamily: F.mono }}>extensions.json</code>,
            so renaming a folder does not re-enable it.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            A contributed language server appears under Language Servers, labelled with the extension it
            came from. Disabling the extension is what turns it off.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            A contributed command appears in the command palette, labelled with the extension it came from.
            A contributed keybinding works immediately, but only on a chord Haru has not bound itself — an
            extension can add a shortcut, never take one over.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            A contributed language is registered with the editor and its file extensions open as it. A
            language id Haru already has is never replaced — Haru keeps its own grammar and the collision is
            written to the log, so an extension that ships an already-supported id is visible rather than
            silently inert.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={CheckmarkCircle01Icon} size={13} strokeWidth={1.5} color="var(--success)" />
            A contributed snippet table is read from the extension folder and offered in the editor for the
            language it names. Disabling an extension takes effect straight away: its snippets disappear and
            its file extensions stop routing to its language.
          </span>
          <span style={{ display: 'flex', alignItems: 'center', gap: 7, color: 'var(--text-muted)' }}>
            <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
            Invoking a contributed command reports that it has no implementation. That arrives with the
            extension host — running an extension's code is the next layer, not this one.
          </span>
        </div>
      </Section>
    </div>
  );
}